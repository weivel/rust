//! The plan's plugins as one run activates them: each registered from its manifest, its scope opened, its events
//! offered when it declares any, and activated alone, in the plan's order; every one released on the way out, then its
//! scope, then its events.

use std::path::Path;
use std::sync::{Arc, Mutex};

use super::compatibility::{judged, offers_of};
use super::events::{OpenedEvents, RunEvents};
use super::options::{ProgramLog, text_for_c};
use super::scopes::{OpenedScope, PluginScopes, ScopeOpening};
use super::stop::StopRequest;
use crate::context::Object;
use crate::core::{
    Answer, ContractRevision, EdgeSource, Handle, Manifest, Offers, OtherPlugin, Refusal,
};
use crate::host::{ActivationState, Entry, Host, LoadedLibrary, MethodResult, Outcome, methods_of};
use crate::standard::{HostOutcome, PlannedPlugin, Standard, plugin_states};

/// One plugin of the plan the core registered.
struct RunPlugin {
    planned: PlannedPlugin,
    manifest: Manifest,
    handle: Handle,
    entry: Arc<dyn Entry>,
    scope: Option<OpenedScope>,
    events: Option<OpenedEvents>,
    activated: bool,
    /// Refused or failed, so nothing it provides will come.
    is_lost: bool,
}

/// A detail as an outcome carries it: set and not empty whenever a reason was given.
fn detail_of(reason: Option<&str>) -> Option<String> {
    reason.filter(|reason| !reason.is_empty()).map(text_for_c)
}

fn outcome(planned: &PlannedPlugin, state: u32, detail: Option<&str>) -> HostOutcome {
    HostOutcome {
        manifest: planned.manifest.clone(),
        state,
        detail: detail_of(detail),
    }
}

fn refused(planned: &PlannedPlugin, detail: &str) -> HostOutcome {
    outcome(planned, plugin_states::REFUSED, Some(detail))
}

fn answer_detail(answer: &Answer) -> String {
    match answer {
        Answer::Refused {
            refusal: Some(refusal),
            ..
        } => refusal.detail.clone(),
        other => other.to_string(),
    }
}

/// The manifest at `path` as the standard read it, or why it could not be read.
fn manifest_at(standard: &Standard, path: &str) -> Result<Manifest, String> {
    let json = std::fs::read(path)
        .map_err(|error| format!("its manifest {path} could not be read: {error}"))?;
    standard
        .load_manifest(&json)
        .map(|loaded| loaded.manifest)
        .map_err(|refused| format!("the standard refused its manifest {path}: {refused}"))
}

/// How an action the plan names is run: the method or action to call, or why there is none.
pub(super) type Planned = Result<Box<dyn Fn(Option<&crate::host::Tree>) -> MethodResult>, String>;

pub(super) struct PluginRun {
    host: Host,
    standard: Standard,
    entry_symbol: Option<String>,
    log: ProgramLog,
    scopes: PluginScopes,
    events: RunEvents,
    /// Told which plugin is being released, for whoever bounds the run's end.
    stop: StopRequest,
    /// What every plugin is offered beside its own scope.
    offered: Vec<ContractRevision>,
    registered: Mutex<Vec<RunPlugin>>,
}

impl PluginRun {
    /// The plugins of a run whose scopes are asked of the first of `libraries` that serves `weivel.scope`, and whose
    /// events `events` carries.
    pub(super) fn new(
        host: Host,
        standard: Standard,
        entry_symbol: Option<String>,
        log: ProgramLog,
        libraries: &[LoadedLibrary],
        events: RunEvents,
        stop: StopRequest,
    ) -> PluginRun {
        let mut scopes = PluginScopes::new(
            host.clone(),
            standard.service_ids().clone(),
            Arc::new(standard.contracts_reader().clone()),
            log.clone(),
        );
        scopes.ask_of(libraries);
        let offered = offers_of(&standard, libraries);
        PluginRun {
            host,
            standard,
            entry_symbol,
            log,
            scopes,
            events,
            stop,
            offered,
            registered: Mutex::new(Vec::new()),
        }
    }

    fn registered(&self) -> std::sync::MutexGuard<'_, Vec<RunPlugin>> {
        self.registered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Reads every manifest of the plan, then registers each plugin and opens its scope, all before the first activation,
    /// since whether one can be given what it needs depends on what the others are offered, those later in the plan too.
    /// Answers each plugin's handle, or its outcome when it was refused already, in the plan's order.
    pub(super) fn admit_every(
        &self,
        planned: &[PlannedPlugin],
    ) -> Vec<Result<Handle, HostOutcome>> {
        let manifests: Vec<_> = planned
            .iter()
            .map(|plugin| manifest_at(&self.standard, &plugin.manifest))
            .collect();
        let provided_beside = |place: usize, id: &str| {
            manifests.iter().enumerate().any(|(other, manifest)| {
                other != place
                    && manifest.as_ref().is_ok_and(|manifest| {
                        manifest
                            .services_provided
                            .iter()
                            .any(|offer| offer.id == id)
                    })
            })
        };
        planned
            .iter()
            .enumerate()
            .map(|(place, plugin)| {
                self.while_activating(plugin, || {
                    self.admit(plugin, manifests[place].clone(), &|id| {
                        provided_beside(place, id)
                    })
                })
                .map_err(|detail| refused(plugin, &detail))
            })
            .collect()
    }

    /// Runs `step` of the activation of `planned`, noted as what the run waits on.
    fn while_activating<Answer>(
        &self,
        planned: &PlannedPlugin,
        step: impl FnOnce() -> Answer,
    ) -> Answer {
        self.stop
            .note_holding(Some(format!("{} has not activated", planned.manifest)));
        let answer = step();
        self.stop.note_holding(None);
        answer
    }

    fn admit(
        &self,
        planned: &PlannedPlugin,
        manifest: Result<Manifest, String>,
        provided_elsewhere: &dyn Fn(&str) -> bool,
    ) -> Result<Handle, String> {
        let handle = self.register(planned, manifest?)?;
        match self
            .scopes
            .open(handle, &planned.manifest, provided_elsewhere)
        {
            ScopeOpening::Opened(scope) => {
                self.with_plugin(handle, |plugin| plugin.scope = Some(scope));
                Ok(handle)
            }
            ScopeOpening::Refused(detail) => {
                self.with_plugin(handle, |plugin| plugin.is_lost = true);
                Err(detail)
            }
        }
    }

    /// Activates one admitted plugin and answers what became of it: what it was built with compared, then its events
    /// offered, then its activation, each step only once the one before it passed. A plugin whose activation was not
    /// ACTIVATED has its events closed at once.
    pub(super) fn activate(&self, planned: &PlannedPlugin, handle: Handle) -> HostOutcome {
        let outcome = self.while_activating(planned, || self.attempt(planned, handle));
        let is_activated = outcome.state == plugin_states::ACTIVATED;
        self.with_plugin(handle, |plugin| {
            plugin.activated = is_activated;
            plugin.is_lost = !is_activated;
        });
        outcome
    }

    fn attempt(&self, planned: &PlannedPlugin, handle: Handle) -> HostOutcome {
        match self.judged(handle).and_then(|()| self.events.open(handle)) {
            Ok(events) => self.with_plugin(handle, |plugin| plugin.events = events),
            Err(detail) => {
                self.release_scope_of(handle);
                return refused(planned, &detail);
            }
        }
        let outcome = self.activate_registered(planned, handle);
        if outcome.state != plugin_states::ACTIVATED {
            self.with_plugin(handle, |plugin| {
                if let Some(events) = plugin.events.as_mut() {
                    self.events.close(events);
                }
            });
        }
        outcome
    }

    /// What `plugin` is offered but for what the run's plugins provide.
    fn offered_to(&self, plugin: &RunPlugin) -> Vec<ContractRevision> {
        let scope = plugin
            .scope
            .as_ref()
            .map_or(&[][..], OpenedScope::revisions);
        [self.offered.as_slice(), scope].concat()
    }

    /// Whether `handle` can be given what it was built with, by what it is offered and by the other plugins of the run
    /// that are activated or still to come.
    fn judged(&self, handle: Handle) -> Result<(), String> {
        let (manifest, offers) = {
            let registered = self.registered();
            let asked = registered
                .iter()
                .find(|plugin| plugin.handle == handle)
                .ok_or("the run holds no such plugin")?;
            let others = registered
                .iter()
                .filter(|plugin| plugin.handle != handle && !plugin.is_lost)
                .map(|plugin| OtherPlugin {
                    manifest: plugin.manifest.clone(),
                    contracts: self.offered_to(plugin),
                    active: plugin.activated,
                })
                .collect();
            let offers = Offers {
                contracts: self.offered_to(asked),
                complete: true,
                others,
            };
            (asked.manifest.clone(), offers)
        };
        judged(&self.host, handle, &manifest, &offers, &self.log)
    }

    /// Delivers on the run's thread what the event bus holds.
    pub(super) fn deliver(&self) {
        self.events.deliver();
    }

    /// Releases the scope of `handle`, which was refused what it was built with or its events.
    fn release_scope_of(&self, handle: Handle) {
        let scope = self
            .registered()
            .iter_mut()
            .find(|plugin| plugin.handle == handle)
            .and_then(|plugin| plugin.scope.take());
        if let Some(mut scope) = scope {
            for failure in scope.release() {
                self.log
                    .error(format!("A scope could not be released: {failure}"));
            }
        }
    }

    fn with_plugin(&self, handle: Handle, change: impl FnOnce(&mut RunPlugin)) {
        if let Some(plugin) = self
            .registered()
            .iter_mut()
            .find(|plugin| plugin.handle == handle)
        {
            change(plugin);
        }
    }

    fn register(&self, planned: &PlannedPlugin, manifest: Manifest) -> Result<Handle, String> {
        let entry = self
            .host
            .entry_on_disk(Path::new(&planned.entry), self.entry_symbol.as_deref());
        let handle = self
            .host
            .register(manifest.clone(), entry.clone())
            .map_err(|answer| {
                format!(
                    "the core refused to register it: {}",
                    answer_detail(&answer)
                )
            })?;
        self.registered().push(RunPlugin {
            planned: planned.clone(),
            manifest,
            handle,
            entry,
            scope: None,
            events: None,
            activated: false,
            is_lost: false,
        });
        Ok(handle)
    }

    fn activate_registered(&self, planned: &PlannedPlugin, handle: Handle) -> HostOutcome {
        let activation = match self.host.activate(&[handle], EdgeSource::CAPABILITIES) {
            Ok(activation) => activation,
            Err(answer) => return refused(planned, &answer_detail(&answer)),
        };
        if let Some(refusal) = activation
            .plan
            .refusals
            .iter()
            .find(|refused| refused.plugin == handle)
        {
            return refused(planned, &refusal.refusal.detail);
        }
        match activation.outcomes.first() {
            Some(outcome) => self.outcome_of(planned, &outcome.wait()),
            None => refused(planned, "the core planned no activation of it"),
        }
    }

    /// A plugin quarantined for what its activate failed with keeps the reason in its ledger row, not its outcome.
    fn outcome_of(&self, planned: &PlannedPlugin, activated: &Outcome) -> HostOutcome {
        match activated.state {
            ActivationState::Active => outcome(planned, plugin_states::ACTIVATED, None),
            ActivationState::Refused => refused(
                planned,
                activated
                    .refusal
                    .as_ref()
                    .map_or("", |refusal| refusal.detail.as_str()),
            ),
            _ => {
                let reason = activated
                    .refusal
                    .as_ref()
                    .map(|refusal| refusal.detail.clone())
                    .filter(|detail| !detail.is_empty())
                    .or_else(|| self.ledger_reason(activated.plugin));
                outcome(planned, plugin_states::FAILED, reason.as_deref())
            }
        }
    }

    fn ledger_reason(&self, plugin: Handle) -> Option<String> {
        let ledger = self.host.ledger().ok()?;
        ledger
            .into_iter()
            .find(|row| row.plugin == plugin)
            .map(|row| row.refusal)
            .map(|refusal: Refusal| refusal.detail)
    }

    fn activated(&self, manifest: &str) -> Option<(Handle, Arc<dyn Entry>)> {
        self.registered()
            .iter()
            .find(|plugin| plugin.planned.manifest == manifest && plugin.activated)
            .map(|plugin| (plugin.handle, plugin.entry.clone()))
    }

    /// The action `name` of the entry of the plugin whose manifest the plan names `manifest`, or why there is none.
    pub(super) fn action_of(&self, manifest: Option<&str>, name: Option<&str>) -> Planned {
        let (Some(manifest), Some(name)) = (manifest, name) else {
            return Err("the plan names no action to run".to_owned());
        };
        let (_, entry) = self
            .activated(manifest)
            .ok_or_else(|| format!("the plugin {manifest} was not activated"))?;
        let actions = entry.actions();
        if !actions.offers(name) {
            return Err(format!("the plugin {manifest} offers no action {name}"));
        }
        let name = name.to_owned();
        Ok(Box::new(move |arguments| {
            actions
                .call(&name, arguments)
                .unwrap_or_else(|| Err(format!("the action {name} is offered no longer").into()))
        }))
    }

    /// The method `method` of the service object the plugin whose manifest the plan names `manifest` itself
    /// registered under `service`, or why there is none; the entry's actions are never read.
    pub(super) fn method_of(&self, manifest: Option<&str>, service: &str, method: &str) -> Planned {
        let Some(manifest) = manifest else {
            return Err("the plan names no action to run".to_owned());
        };
        let (handle, _) = self
            .activated(manifest)
            .ok_or_else(|| format!("the plugin {manifest} was not activated"))?;
        let object = self
            .host
            .service_registered_by(handle, service)
            .ok_or_else(|| format!("the plugin {manifest} does not provide {service}"))?;
        let methods = methods_of(&object)
            .filter(|methods| methods.offers(method))
            .ok_or_else(|| {
                format!("the service {service} of {manifest} offers no method {method}")
            })?;
        let method = method.to_owned();
        Ok(Box::new(move |arguments| {
            methods
                .call(&method, arguments)
                .unwrap_or_else(|| Err(format!("the method {method} is offered no longer").into()))
        }))
    }

    /// Releases the plan's plugin `import_name` alone, the run withdrawing none of its providers first; `false` when the
    /// plan has none of that name or the host refused the release.
    pub(super) fn release_alone(&self, import_name: &str) -> bool {
        let handle = self
            .registered()
            .iter()
            .find(|plugin| plugin.manifest.import_name == import_name)
            .map(|plugin| plugin.handle);
        handle.is_some_and(|handle| self.host.release(handle).wait().is_ok())
    }

    /// The object the plugin whose manifest's import name is `import_name` itself registered under `id`.
    pub(super) fn service_of(&self, import_name: &str, id: &str) -> Option<Object> {
        let handle = self
            .registered()
            .iter()
            .find(|plugin| plugin.manifest.import_name == import_name)
            .map(|plugin| plugin.handle)?;
        self.host.service_registered_by(handle, id)
    }

    /// The handle and import name of every plugin of the plan that was activated, in the plan's order.
    pub(super) fn activated_plugins(&self) -> Vec<(Handle, String)> {
        self.registered()
            .iter()
            .filter(|plugin| plugin.activated)
            .map(|plugin| (plugin.handle, plugin.manifest.import_name.clone()))
            .collect()
    }

    /// Releases every plugin registered, the last first, then its scope, then its events, each whatever became of the
    /// one before; then ends the event bus.
    pub(super) fn release_every(&self) {
        let mut taken = std::mem::take(&mut *self.registered());
        for plugin in taken.iter_mut().rev() {
            self.stop
                .note_holding(Some(format!("{} has not left", plugin.planned.manifest)));
            if let Err(answer) = self.host.release(plugin.handle).wait() {
                self.log.error(format!(
                    "{} could not be released: {answer}",
                    plugin.planned.manifest
                ));
            }
            if let Some(scope) = plugin.scope.as_mut() {
                for failure in scope.release() {
                    self.log.error(format!(
                        "The scope of {} could not be released: {failure}",
                        plugin.planned.manifest
                    ));
                }
            }
            if let Some(events) = plugin.events.take() {
                self.events.forget(events);
            }
        }
        self.stop.note_holding(None);
        self.events.end();
    }
}
