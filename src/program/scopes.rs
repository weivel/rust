//! The scopes a run's plugins are given, from whichever loaded library serves `weivel.scope`, or none.

use std::sync::Arc;

use super::options::ProgramLog;
use crate::context::Object;
use crate::core::Handle;
use crate::host::{BoundDefinition, DescriptionCheck, Host, LoadedLibrary, PluginOffer};
use crate::standard::{Scope, ScopeService, Scopes, StandardServiceIds};

/// A plugin's scope once opened: its definitions offered to it alone, until [`OpenedScope::release`] withdraws them
/// and frees it.
#[derive(Default)]
pub(super) struct OpenedScope {
    offers: Vec<PluginOffer>,
    scope: Option<Scope>,
}

impl OpenedScope {
    /// Withdraws every offer, then frees the scope, each whatever became of the one before, answering every failure.
    pub(super) fn release(&mut self) -> Vec<String> {
        let failures = self
            .offers
            .drain(..)
            .filter_map(|offer| {
                offer
                    .withdraw()
                    .err()
                    .map(|answer| format!("{} could not be withdrawn: {answer}", offer.id()))
            })
            .collect();
        if let Some(scope) = self.scope.take() {
            scope.release();
        }
        failures
    }
}

/// What opening a plugin's scope came to.
pub(super) enum ScopeOpening {
    Opened(OpenedScope),
    /// The provider refused it, or its definitions could not be offered, saying why.
    Refused(String),
}

/// A definition a scope answers and the id it is offered under, none where the provider answered NULL.
struct ScopeMember {
    id: Option<String>,
    definition: Option<BoundDefinition>,
}

pub(super) struct PluginScopes {
    host: Host,
    ids: StandardServiceIds,
    check: Arc<dyn DescriptionCheck>,
    provider: Option<Scopes>,
    log: ProgramLog,
}

fn shown(id: &Option<String>) -> &str {
    id.as_deref().unwrap_or("(no id)")
}

impl PluginScopes {
    pub(super) fn new(
        host: Host,
        ids: StandardServiceIds,
        check: Arc<dyn DescriptionCheck>,
        log: ProgramLog,
    ) -> PluginScopes {
        PluginScopes {
            host,
            ids,
            check,
            provider: None,
            log,
        }
    }

    /// Asks every scope of the first of `libraries` that serves a described `weivel.scope`.
    pub(super) fn ask_of(&mut self, libraries: &[LoadedLibrary]) {
        self.provider = libraries
            .iter()
            .find_map(|library| library.described(&self.ids.scope))
            .map(Scopes::of);
    }

    /// Opens the scope of `plugin`, whose manifest the plan names `manifest`, and offers each definition it answers
    /// to that plugin alone: the four under the standard's id for each, then each further service under its own id
    /// once the standard's check alone passed its description; with no provider, it offers nothing. `others` are the
    /// run's other plugins, an id one of them registered being refused. A scope refused, or one whose definitions
    /// cannot be offered, answers why; one offered in part has every offer withdrawn and is freed again before it
    /// answers.
    pub(super) fn open(&self, plugin: Handle, manifest: &str, others: &[Handle]) -> ScopeOpening {
        let Some(provider) = &self.provider else {
            return ScopeOpening::Opened(OpenedScope::default());
        };
        let scope = match provider.open(manifest) {
            Ok(Some(scope)) => scope,
            Ok(None) => return ScopeOpening::Opened(OpenedScope::default()),
            Err(refused) => {
                return ScopeOpening::Refused(
                    refused
                        .detail
                        .clone()
                        .unwrap_or_else(|| refused.to_string()),
                );
            }
        };
        let mut opened = OpenedScope {
            offers: Vec::new(),
            scope: None,
        };
        let refused = self
            .members_of(&scope, others)
            .and_then(|members| self.offer_each(plugin, &members, &mut opened.offers));
        opened.scope = Some(scope);
        match refused {
            Ok(()) => ScopeOpening::Opened(opened),
            Err(detail) => {
                for failure in opened.release() {
                    self.log.error(format!(
                        "A scope that could not be offered could not be released either: {failure}"
                    ));
                }
                ScopeOpening::Refused(detail)
            }
        }
    }

    /// The four and every further service of `scope`, each further one judged and bound before anything is offered.
    fn members_of(&self, scope: &Scope, others: &[Handle]) -> Result<Vec<ScopeMember>, String> {
        let standard = [
            (&self.ids.config, &scope.config),
            (&self.ids.secrets, &scope.secrets),
            (&self.ids.paths, &scope.paths),
            (&self.ids.log, &scope.log),
        ]
        .into_iter()
        .filter_map(|(id, definition)| {
            definition.clone().map(|definition| ScopeMember {
                id: Some(id.clone()),
                definition: Some(definition),
            })
        });
        let further = scope
            .services
            .iter()
            .map(|service| self.further_member(service, others))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(standard.chain(further).collect())
    }

    /// One further service, its definition bound, or why its plugin is refused. A NULL or empty id, a NULL definition,
    /// an id given twice and an id a loaded library declares are each refused as the service is offered, so none is
    /// judged twice here.
    fn further_member(
        &self,
        service: &ScopeService,
        others: &[Handle],
    ) -> Result<ScopeMember, String> {
        if let Some(id) = &service.id {
            if self.is_standard_id(id) {
                return Err(format!(
                    "its scope answers a further service under {id}, one of the standard's own ids"
                ));
            }
            if self.another_provides(others, id) {
                return Err(format!(
                    "its scope answers a further service under {id}, which another plugin provides"
                ));
            }
        }
        let definition = match &service.definition {
            Some(unbound) => Some(unbound.bind(self.check.as_ref()).map_err(|answer| {
                format!(
                    "its scope answers the further service {} with a description the standard refuses: {answer}",
                    shown(&service.id)
                )
            })?),
            None => None,
        };
        Ok(ScopeMember {
            id: service.id.clone(),
            definition,
        })
    }

    fn is_standard_id(&self, id: &str) -> bool {
        let ids = &self.ids;
        [
            &ids.config,
            &ids.secrets,
            &ids.paths,
            &ids.log,
            &ids.host,
            &ids.scope,
        ]
        .into_iter()
        .any(|standard| standard == id)
    }

    fn another_provides(&self, others: &[Handle], id: &str) -> bool {
        others
            .iter()
            .any(|other| self.host.service_registered_by(*other, id).is_some())
    }

    /// Offers each member to `plugin` alone, keeping every offer in `offers`, or answers why the first that could not
    /// be offered was refused.
    fn offer_each(
        &self,
        plugin: Handle,
        members: &[ScopeMember],
        offers: &mut Vec<PluginOffer>,
    ) -> Result<(), String> {
        for member in members {
            let refused = |why: &str| {
                format!(
                    "its scope could not be offered: {} could not be offered to it: {why}",
                    shown(&member.id)
                )
            };
            let Some(id) = &member.id else {
                return Err(refused("it is answered under no id"));
            };
            let Some(definition) = &member.definition else {
                return Err(refused("it is answered with no definition"));
            };
            let object: Object = Arc::new(definition.clone());
            let offer = self
                .host
                .offer_to_plugin(plugin, id, object)
                .map_err(|answer| refused(&answer.to_string()))?;
            offers.push(offer);
        }
        Ok(())
    }
}
