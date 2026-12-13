//! The run's providers across: each export's capabilities provided once their plugins are active, a C provider
//! served by the engine and a Rust `Methods` served HOST_NATIVE on the driver's pool, each withdrawn once the core says
//! its implementation left, its plugin no longer ACTIVE, and every one at the run's end.

use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use super::{Crossing, IDLE_WARNING, Provider, Served, Shared, State, locked};
use crate::context::{CapabilityWatcher, Object};
use crate::core::Handle;
use crate::host::{BoundDefinition, NativeContract, methods_of};
use crate::standard::PlannedExport;
use crate::standard::wire::{self, EngineProvider};

const SERVED_BY_ENGINE: u32 = 1;
const STATUS_REFUSED: u32 = 3;

/// How one plugin's capabilities are served to one export.
enum Serving {
    /// C definitions the engine calls itself, each in the capabilities' order.
    Engine(Vec<usize>),
    /// A Rust provider's methods, answering each capability's contract, in the capabilities' order.
    Native(Vec<Served>),
}

pub(super) unsafe extern "C" fn on_serve(
    context: *mut c_void,
    call: u64,
    token: u64,
    capability: u32,
    operation: u32,
    _blocking: u32,
    native: *mut c_void,
    _inputs: *const u8,
    _inputs_length: usize,
) {
    let shared = Shared::shared_of(context);
    let served = locked(&shared.state)
        .served
        .get(&token)
        .and_then(|served| served.get(capability as usize))
        .cloned();
    let kind = served.as_ref().map_or(CancelKind::Neither, |served| {
        CancelKind::of(&served.contract, operation)
    });
    shared.changed(|state| kind.begins(state));
    let status = match served {
        // SAFETY: a HOST_NATIVE SERVE's native arguments are one pointer per parameter, the engine's until answered.
        Some(served) => unsafe {
            served
                .contract
                .serve(&served.methods, operation, native.cast_const().cast())
        },
        None => STATUS_REFUSED,
    };
    let answered = shared.with_wire(|wire| {
        // SAFETY: the call is the SERVE record's, answered once; a native answer stages nothing in an area.
        unsafe { (wire.api().answer)(wire.engine, std::ptr::null_mut(), call, status) }
    });
    if let Some(outcome) = answered.filter(|outcome| *outcome != wire::ENGINE_DONE) {
        shared.log.warn(format!(
            "A call another program made into a provider of this one was answered {status} and the wire refused the \
             answer: outcome {outcome}"
        ));
    }
    shared.changed(|state| kind.ends(state));
}

/// Whether the run's end still waits, `elapsed` into its wait, for a cancel: one being served, or one of the `expected`
/// begun that has not begun yet while a call it would cancel is still served, for one warning interval at most.
fn waits_for_cancels(state: &State, expected: u64, elapsed: Duration) -> bool {
    let awaiting_a_start =
        state.cancels_begun < expected && state.cancellable > 0 && elapsed < IDLE_WARNING;
    state.cancelling > 0 || awaiting_a_start
}

/// What a served call is to a cancel of its description.
#[derive(Clone, Copy)]
enum CancelKind {
    Cancelling,
    Cancellable,
    Neither,
}

impl CancelKind {
    fn of(contract: &NativeContract, operation: u32) -> CancelKind {
        if contract.is_cancelling(operation) {
            CancelKind::Cancelling
        } else if contract.is_cancelled(operation) {
            CancelKind::Cancellable
        } else {
            CancelKind::Neither
        }
    }

    fn begins(self, state: &mut State) {
        match self {
            CancelKind::Cancelling => {
                state.cancelling += 1;
                state.cancels_begun += 1;
            }
            CancelKind::Cancellable => state.cancellable += 1,
            CancelKind::Neither => {}
        }
    }

    fn ends(self, state: &mut State) {
        match self {
            CancelKind::Cancelling => state.cancelling -= 1,
            CancelKind::Cancellable => state.cancellable -= 1,
            CancelKind::Neither => {}
        }
    }
}

/// Runs a release of what a served call answered, by the contract of the capability the RELEASE record names.
pub(super) unsafe extern "C" fn on_release(
    context: *mut c_void,
    token: u64,
    _connection: u64,
    capability: u32,
    operation: u32,
    released: u64,
) {
    let shared = Shared::shared_of(context);
    let served = locked(&shared.state)
        .served
        .get(&token)
        .and_then(|served| served.get(capability as usize))
        .cloned();
    if let Some(served) = served {
        served
            .contract
            .release(&served.methods, operation, released);
    }
}

pub(super) unsafe extern "C" fn on_provider_idle(context: *mut c_void, provider: u64) {
    Shared::shared_of(context).changed(|state| {
        for idle in state
            .providers
            .iter_mut()
            .filter(|kept| kept.id == provider)
        {
            idle.idle = true;
        }
    });
}

/// Hears from the host's own context each implementation of a served capability that leaves, and withdraws whatever
/// provider serves it.
struct ImplementationWatch {
    shared: Weak<Shared>,
}

impl CapabilityWatcher for ImplementationWatch {
    fn provided(&self, _implementation: &Object) {}

    /// @implNote Runs on the host's dispatch, outside every lock of the host's, so it takes the crossing's itself.
    fn withdrawn(&self, implementation: &Object) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let mut state = locked(&shared.state);
        for provider in state.providers.iter_mut().filter(|provider| {
            !provider.withdrawn
                && provider
                    .implementations
                    .iter()
                    .any(|served| Arc::ptr_eq(served, implementation))
        }) {
            provider.withdrawn = true;
            let id = provider.id;
            shared.with_wire(|wire| {
                // SAFETY: the engine lives until the driver is destroyed.
                unsafe { (wire.api().withdraw)(wire.engine, id) };
            });
        }
    }
}

fn identity_of(shared: &Shared, plugin: Handle) -> Option<String> {
    let row = shared
        .host
        .ledger()
        .ok()?
        .into_iter()
        .find(|row| row.plugin == plugin)?;
    Some(if row.identity.is_empty() {
        row.import_name
    } else {
        row.identity
    })
}

impl Crossing {
    /// Provides each export's capabilities from `plugins`, each the handle and import name of a plugin the run
    /// activated.
    pub(in crate::program) fn provide_exports(&self, plugins: &[(Handle, String)]) {
        self.watches_exports();
        for (planned, export_id) in self.plan.exports.iter().zip(self.export_ids.clone()) {
            if export_id == 0 {
                continue;
            }
            for (plugin, import_name) in plugins {
                self.provides(export_id, planned, *plugin, import_name);
            }
        }
    }

    /// Watches, from the host's own context, each capability an export of the run names whose contract crossed, once
    /// each, so a provider whose plugin leaves ACTIVE mid-run, quarantined or released, is withdrawn on the core's word.
    fn watches_exports(&self) {
        let shared = &self.shared;
        let context = match shared.host.host_context() {
            Ok(context) => context,
            Err(answer) => {
                shared.log.error(format!(
                    "The run's exports cannot be watched, so a provider is withdrawn only at the run's end: {answer}"
                ));
                return;
            }
        };
        let mut watched: Vec<&str> = Vec::new();
        for (planned, export_id) in self.plan.exports.iter().zip(&self.export_ids) {
            for capability in &planned.capabilities {
                if *export_id == 0
                    || watched.contains(&capability.as_str())
                    || shared.contract(capability).is_none()
                {
                    continue;
                }
                watched.push(capability);
                let watcher = Arc::new(ImplementationWatch {
                    shared: Arc::downgrade(shared),
                });
                match context.watch_capability(capability, watcher) {
                    Ok(watching) => locked(&self.watches).push(watching),
                    Err(answer) => shared.log.error(format!(
                        "{capability} cannot be watched, so a provider of it is withdrawn only at the run's end: \
                         {answer}"
                    )),
                }
            }
        }
    }

    /// Stops every watch, so no provider is withdrawn on the core's word once the run withdraws them all itself.
    fn stops_watching(&self) {
        for watching in std::mem::take(&mut *locked(&self.watches)) {
            let _ = watching.stop();
        }
    }

    /// The capabilities of `planned` the plugin provides whose contract crossed, and how they are served.
    fn collects(
        &self,
        planned: &PlannedExport,
        plugin: Handle,
        import_name: &str,
    ) -> Option<(Vec<String>, Vec<Object>, Serving)> {
        let shared = &self.shared;
        let provided: Vec<(String, crate::context::Object)> = planned
            .capabilities
            .iter()
            .filter(|capability| shared.contract(capability).is_some())
            .filter_map(|capability| {
                shared
                    .host
                    .implementation_provided_by(plugin, capability)
                    .map(|object| (capability.clone(), object))
            })
            .collect();
        if provided.is_empty() {
            return None;
        }
        let definitions: Option<Vec<usize>> = provided
            .iter()
            .map(|(_, object)| {
                object
                    .downcast_ref::<BoundDefinition>()
                    .map(BoundDefinition::address)
            })
            .collect();
        let capabilities: Vec<String> = provided
            .iter()
            .map(|(capability, _)| capability.clone())
            .collect();
        let implementations: Vec<Object> =
            provided.iter().map(|(_, object)| object.clone()).collect();
        if let Some(definitions) = definitions {
            return Some((capabilities, implementations, Serving::Engine(definitions)));
        }
        let mut served = Vec::with_capacity(provided.len());
        for (capability, object) in &provided {
            served.push(Self::served(shared, import_name, capability, object)?);
        }
        Some((capabilities, implementations, Serving::Native(served)))
    }

    /// The methods `object` offers, bound to answer `capability`'s contract.
    fn served(
        shared: &Shared,
        import_name: &str,
        capability: &str,
        object: &crate::context::Object,
    ) -> Option<Served> {
        let Some(methods) = methods_of(object) else {
            shared.log.error(format!(
                "{import_name} cannot be served: its {capability} is neither a Methods nor a bound definition, and a \
                 provider is served one way for every capability of an export"
            ));
            return None;
        };
        let description = shared.contract(capability)?;
        // SAFETY: the description is a checked contract of a library loaded for the whole run.
        match unsafe { NativeContract::of(description) } {
            Ok(contract) => Some(Served {
                methods,
                contract: Arc::new(contract),
            }),
            Err(detail) => {
                shared.log.error(format!(
                    "{import_name} cannot be served: {capability}'s contract: {detail}"
                ));
                None
            }
        }
    }

    fn provides(&self, export_id: u64, planned: &PlannedExport, plugin: Handle, import_name: &str) {
        let shared = &self.shared;
        let Some((capabilities, implementations, serving)) =
            self.collects(planned, plugin, import_name)
        else {
            return;
        };
        let (Some(identity), Ok(name)) = (identity_of(shared, plugin), CString::new(import_name))
        else {
            return;
        };
        let Ok(identity) = CString::new(identity) else {
            return;
        };
        let texts: Vec<CString> = capabilities
            .iter()
            .filter_map(|capability| CString::new(capability.as_str()).ok())
            .collect();
        let pointers: Vec<*const c_char> = texts.iter().map(|text| text.as_ptr()).collect();
        let mut state = locked(&shared.state);
        let token = state.next_token;
        state.next_token += 1;
        let (serving_kind, definitions) = match &serving {
            Serving::Engine(definitions) => (
                SERVED_BY_ENGINE,
                definitions
                    .iter()
                    .map(|address| *address as *const c_void)
                    .collect(),
            ),
            Serving::Native(_) => (
                wire::SERVED_BY_HOST_NATIVE,
                vec![std::ptr::null(); pointers.len()],
            ),
        };
        if let Serving::Native(served) = serving {
            state.served.insert(token, served);
        }
        let provider = EngineProvider {
            size: size_of::<EngineProvider>() as u32,
            capability: std::ptr::null(),
            import_name: name.as_ptr(),
            identity: identity.as_ptr(),
            serving: serving_kind,
            definition: std::ptr::null(),
            token,
            capabilities: pointers.as_ptr(),
            definitions: definitions.as_ptr(),
            capability_count: pointers.len(),
        };
        let provided = shared.with_wire(|wire| {
            let mut id = 0;
            // SAFETY: the provider is read for the call; each C definition lives while its library is loaded.
            let outcome =
                unsafe { (wire.api().provide)(wire.engine, export_id, &provider, &mut id) };
            (outcome == wire::ENGINE_DONE).then_some(id)
        });
        match provided.flatten() {
            Some(id) => state.providers.push(Provider {
                id,
                plugin,
                implementations,
                import_name: import_name.to_owned(),
                withdrawn: false,
                idle: false,
            }),
            None => {
                state.served.remove(&token);
                drop(state);
                shared.log.error(format!(
                    "{import_name} cannot be served: the engine refused it"
                ));
            }
        }
    }

    /// Withdraws every provider of `plugin`, or of every plugin for `None`.
    fn withdraws(&self, plugin: Option<Handle>) {
        let shared = &self.shared;
        let mut state = locked(&shared.state);
        for provider in state.providers.iter_mut().filter(|provider| {
            !provider.withdrawn && plugin.is_none_or(|plugin| provider.plugin == plugin)
        }) {
            provider.withdrawn = true;
            let id = provider.id;
            shared.with_wire(|wire| {
                // SAFETY: the engine lives until the driver is destroyed.
                unsafe { (wire.api().withdraw)(wire.engine, id) };
            });
        }
    }

    /// Waits until the engine says each withdrawn provider of `plugin`, or of every plugin for `None`, is idle.
    fn awaits_idle(&self, plugin: Option<Handle>) {
        let shared = &self.shared;
        let mut warns_at = Instant::now() + IDLE_WARNING;
        let mut state = locked(&shared.state);
        loop {
            let waiting = state
                .providers
                .iter()
                .find(|provider| {
                    provider.withdrawn
                        && !provider.idle
                        && plugin.is_none_or(|plugin| provider.plugin == plugin)
                })
                .map(|provider| provider.import_name.clone());
            let Some(waiting) = waiting else {
                return;
            };
            if Instant::now() >= warns_at {
                shared.log.warn(format!(
                    "The run waits for {waiting} to be idle: a call into it, or a hold of what it handed across, \
                     has not ended"
                ));
                warns_at = Instant::now() + IDLE_WARNING * 12;
            }
            state = shared
                .changed
                .wait_timeout(state, warns_at.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }

    /// At the run's end, before its plugins are released: withdraws every provider, so the engine refuses every later
    /// call into one, and ends every connection the run's exports accepted, which fails each call waiting on one at
    /// once.
    pub(in crate::program) fn stop_serving(&self) {
        self.stops_watching();
        self.withdraws(None);
        let expected = self.cancels_expected();
        self.ends_accepted();
        self.awaits_cancels(expected);
    }

    /// The count of cancels begun the run reaches once each call a cancel can end, served now, has had its cancel
    /// begun.
    fn cancels_expected(&self) -> u64 {
        let state = locked(&self.shared.state);
        state.cancels_begun + state.cancellable as u64
    }

    /// Waits for the cancels the run's ended connections ran, which reach the provider only while its plugin is still
    /// active, so the run deactivates its plugins after; never for the calls they cancel, which a provider ending
    /// them on its cancel or its deactivation ends.
    ///
    /// @implNote The driver hands a cancel to a pool thread with no callback before `serve`, so a cancel is counted
    /// from its `serve`: one the run expects is waited for until its `serve` begins, while a call it would cancel is
    /// still served, for one warning interval, past which it was refused (at the pool's ceiling, say) and the run goes
    /// on. A cancel that has begun never blocks, as its contract says, and is waited for with a warning after each
    /// interval.
    fn awaits_cancels(&self, expected: u64) {
        let shared = &self.shared;
        let started = Instant::now();
        let mut warns_at = started + IDLE_WARNING;
        let mut state = locked(&shared.state);
        loop {
            if !waits_for_cancels(&state, expected, started.elapsed())
                || locked(&shared.wire).is_none()
            {
                return;
            }
            if Instant::now() >= warns_at {
                shared.log.warn(format!(
                    "The run waits for {} cancel(s) a dropped connection ran to answer before it deactivates its \
                     plugins",
                    state.cancelling
                ));
                warns_at = Instant::now() + IDLE_WARNING * 12;
            }
            state = shared
                .changed
                .wait_timeout(state, warns_at.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }

    /// Waits until every provider is idle, once the run's plugins were released. It follows the release rather than
    /// preceding it because a call served in flight ends only when its provider does, which a deactivation tells it;
    /// waiting first held the run's end until the call's own bound ran out.
    pub(in crate::program) fn await_providers_idle(&self) {
        self.awaits_idle(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state once a cancellable call began, a dropped connection's cancel of it began and answered, and the call
    /// itself goes on, as a provider whose cancel finds nothing to end leaves it.
    fn cancel_answered_call_going_on() -> (State, u64) {
        let mut state = State::default();
        CancelKind::Cancellable.begins(&mut state);
        let expected = state.cancels_begun + state.cancellable as u64;
        CancelKind::Cancelling.begins(&mut state);
        CancelKind::Cancelling.ends(&mut state);
        (state, expected)
    }

    #[test]
    fn the_runs_end_never_waits_for_a_call_its_cancel_left_running() {
        let (state, expected) = cancel_answered_call_going_on();
        assert!(!waits_for_cancels(&state, expected, Duration::ZERO));
    }

    #[test]
    fn the_runs_end_waits_for_a_cancel_being_served() {
        let (mut state, expected) = cancel_answered_call_going_on();
        CancelKind::Cancelling.begins(&mut state);
        assert!(waits_for_cancels(&state, expected, IDLE_WARNING * 20));
    }

    #[test]
    fn the_runs_end_waits_one_interval_for_an_expected_cancel_to_begin() {
        let mut state = State::default();
        CancelKind::Cancellable.begins(&mut state);
        let expected = state.cancels_begun + state.cancellable as u64;
        assert!(waits_for_cancels(&state, expected, Duration::ZERO));
        assert!(!waits_for_cancels(&state, expected, IDLE_WARNING));
        CancelKind::Cancellable.ends(&mut state);
        assert!(!waits_for_cancels(&state, expected, Duration::ZERO));
    }
}
