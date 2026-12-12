//! The run's providers across: each export's capabilities provided once their plugins are active, a C provider
//! served by the engine and a Rust `Methods` served HOST_NATIVE on the driver's pool, and each withdrawn before its
//! plugin is deactivated, which waits until the engine says nothing of it is held or in flight.

use std::ffi::{CString, c_char, c_void};
use std::sync::Arc;
use std::time::Instant;

use super::{Crossing, IDLE_WARNING, Provider, Served, Shared, locked};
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
    let status = match served {
        // SAFETY: a HOST_NATIVE SERVE's native arguments are one pointer per parameter, the engine's until answered.
        Some(served) => unsafe {
            served
                .contract
                .serve(&served.methods, operation, native.cast_const().cast())
        },
        None => STATUS_REFUSED,
    };
    shared.with_wire(|wire| {
        // SAFETY: the call is the SERVE record's, answered once; a native answer stages nothing in an area.
        unsafe { (wire.api().answer)(wire.engine, std::ptr::null_mut(), call, status) };
    });
}

/// Runs a release of what a served call answered. A RELEASE record names the provider but not the capability, so
/// each capability's contract is offered the place, and the one that wrote there, or whose operation is the release,
/// ends it.
pub(super) unsafe extern "C" fn on_release(
    context: *mut c_void,
    token: u64,
    operation: u32,
    released: u64,
) {
    let shared = Shared::shared_of(context);
    let served = locked(&shared.state).served.get(&token).cloned();
    for served in served.into_iter().flatten() {
        if served
            .contract
            .release(&served.methods, operation, released)
        {
            return;
        }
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
        for (planned, export_id) in self.plan.exports.iter().zip(self.export_ids.clone()) {
            if export_id == 0 {
                continue;
            }
            for (plugin, import_name) in plugins {
                self.provides(export_id, planned, *plugin, import_name);
            }
        }
    }

    /// The capabilities of `planned` the plugin provides whose contract crossed, and how they are served.
    fn collects(
        &self,
        planned: &PlannedExport,
        plugin: Handle,
        import_name: &str,
    ) -> Option<(Vec<String>, Serving)> {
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
        if let Some(definitions) = definitions {
            return Some((capabilities, Serving::Engine(definitions)));
        }
        let mut served = Vec::with_capacity(provided.len());
        for (capability, object) in &provided {
            served.push(Self::served(shared, import_name, capability, object)?);
        }
        Some((capabilities, Serving::Native(served)))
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
        let Some((capabilities, serving)) = self.collects(planned, plugin, import_name) else {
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
        self.withdraws(None);
        self.ends_accepted();
    }

    /// Waits until every provider is idle, once the run's plugins were released. It follows the release rather than
    /// preceding it because a call served in flight ends only when its provider does, which a deactivation tells it;
    /// waiting first held the run's end until the call's own bound ran out.
    pub(in crate::program) fn await_providers_idle(&self) {
        self.awaits_idle(None);
    }
}
