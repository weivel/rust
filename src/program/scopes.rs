//! The scopes a run's plugins are given, from whichever loaded library serves `weivel.scope`, or none.

use std::sync::Arc;

use super::options::ProgramLog;
use crate::context::Object;
use crate::core::{ContractRevision, Handle};
use crate::host::{BoundDefinition, DescriptionCheck, Host, LoadedLibrary, PluginOffer};
use crate::standard::{Scope, ScopeService, Scopes, StandardServiceIds};

/// An offer a released scope withdraws before the scope is handed back.
pub(super) trait Withdrawable {
    fn withdraw(&self) -> Result<(), String>;
}

impl Withdrawable for PluginOffer {
    fn withdraw(&self) -> Result<(), String> {
        PluginOffer::withdraw(self)
            .map(|_| ())
            .map_err(|answer| format!("{} could not be withdrawn: {answer}", self.id()))
    }
}

/// What a scope's provider answered, handed back once nothing is offered of it.
pub(super) trait HandedBack {
    fn release(&self);
}

impl HandedBack for Scope {
    fn release(&self) {
        Scope::release(self);
    }
}

/// A plugin's scope once opened: its definitions offered to it alone, until [`OpenedScope::release`] withdraws them
/// and frees it.
pub(super) struct OpenedScope<Offer = PluginOffer, Answered = Scope> {
    offers: Vec<Offer>,
    scope: Option<Answered>,
    /// Each definition offered, by id, at the revision its provider was built with.
    revisions: Vec<ContractRevision>,
}

impl<Offer, Answered> Default for OpenedScope<Offer, Answered> {
    fn default() -> Self {
        OpenedScope {
            offers: Vec::new(),
            scope: None,
            revisions: Vec::new(),
        }
    }
}

impl<Offer, Answered> OpenedScope<Offer, Answered> {
    pub(super) fn revisions(&self) -> &[ContractRevision] {
        &self.revisions
    }
}

impl<Offer: Withdrawable, Answered: HandedBack> OpenedScope<Offer, Answered> {
    /// Withdraws every offer, then frees the scope, each whatever became of the one before, answering every failure.
    /// No offer outlives the scope, so a plugin never resolves a definition its provider has freed.
    pub(super) fn release(&mut self) -> Vec<String> {
        let failures = self
            .offers
            .drain(..)
            .filter_map(|offer| offer.withdraw().err())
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

/// Each member at the revision its provider was built with, or why the plugin is refused: one whose description states
/// none leaves nothing to judge the plugin by. A member of no id or no definition is refused as it is offered.
fn revisions_of(members: &[ScopeMember]) -> Result<Vec<ContractRevision>, String> {
    members
        .iter()
        .filter_map(|member| Some((member.id.clone()?, member.definition.as_ref()?.revision())))
        .map(|(id, revision)| match revision {
            0 => Err(format!(
                "its scope answers {id} with a description that states no revision"
            )),
            revision => Ok(ContractRevision { id, revision }),
        })
        .collect()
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

fn is_standard_id(ids: &StandardServiceIds, id: &str) -> bool {
    [
        &ids.config,
        &ids.secrets,
        &ids.paths,
        &ids.log,
        &ids.host,
        &ids.scope,
        &ids.events,
    ]
    .into_iter()
    .any(|standard| standard == id)
}

/// One further service judged before anything is offered, its definition bound through the description beside it once
/// `check` alone passed that description, or why its plugin is refused; `provided_elsewhere` answers whether another
/// plugin registered an id. A NULL or empty id, a NULL definition, an id given twice and an id a loaded library
/// declares are each refused as the service is offered, so none is judged twice here.
fn judged_further_service(
    ids: &StandardServiceIds,
    service: &ScopeService,
    provided_elsewhere: impl Fn(&str) -> bool,
    check: &dyn DescriptionCheck,
) -> Result<ScopeMember, String> {
    if let Some(id) = &service.id {
        if is_standard_id(ids, id) {
            return Err(format!(
                "its scope answers a further service under {id}, one of the standard's own ids"
            ));
        }
        if provided_elsewhere(id) {
            return Err(format!(
                "its scope answers a further service under {id}, which another plugin provides"
            ));
        }
    }
    let definition = match &service.definition {
        Some(unbound) => Some(unbound.bind(check).map_err(|answer| {
            format!(
                "its scope answers the further service {}, which could not be bound: {answer}",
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
            revisions: Vec::new(),
        };
        let refused = self.members_of(&scope, others).and_then(|members| {
            opened.revisions = revisions_of(&members)?;
            self.offer_each(plugin, &members, &mut opened.offers)
        });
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

    fn further_member(
        &self,
        service: &ScopeService,
        others: &[Handle],
    ) -> Result<ScopeMember, String> {
        judged_further_service(
            &self.ids,
            service,
            |id| self.another_provides(others, id),
            self.check.as_ref(),
        )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Answer, DescribedDefinition};

    struct NothingChecked;

    impl DescriptionCheck for NothingChecked {
        fn check(&self, _: &DescribedDefinition) -> Result<(), Answer> {
            unreachable!("a further service is never held to its answered_by")
        }

        fn check_alone(&self, _: &DescribedDefinition) -> Result<(), Answer> {
            unreachable!("a service with no definition binds nothing")
        }
    }

    fn standard_ids() -> StandardServiceIds {
        StandardServiceIds {
            config: "weivel.config".to_owned(),
            secrets: "weivel.secrets".to_owned(),
            paths: "weivel.paths".to_owned(),
            log: "weivel.log".to_owned(),
            scope: "weivel.scope".to_owned(),
            host: "weivel.host".to_owned(),
            events: "weivel.events".to_owned(),
        }
    }

    fn judged(id: &str, provided_elsewhere: bool) -> Result<ScopeMember, String> {
        let service = ScopeService {
            id: Some(id.to_owned()),
            definition: None,
        };
        judged_further_service(
            &standard_ids(),
            &service,
            |_| provided_elsewhere,
            &NothingChecked,
        )
    }

    #[test]
    fn a_further_service_under_any_of_the_standards_seven_ids_is_refused() {
        for id in [
            "weivel.config",
            "weivel.secrets",
            "weivel.paths",
            "weivel.log",
            "weivel.scope",
            "weivel.host",
            "weivel.events",
        ] {
            let refused = judged(id, false).err().unwrap_or_default();
            assert!(
                refused.contains("the standard's own ids"),
                "{id}: {refused}"
            );
        }
    }

    #[test]
    fn a_further_service_under_an_id_another_plugin_provides_is_refused() {
        let refused = judged("gamma:accounts", true).err().unwrap_or_default();
        assert!(refused.contains("another plugin provides"), "{refused}");
    }

    #[test]
    fn a_further_service_with_no_definition_is_left_to_its_offer() {
        let member = judged("stub.null", false).expect("nothing refuses it before its offer");
        assert_eq!(member.id.as_deref(), Some("stub.null"));
        assert!(member.definition.is_none());
    }

    struct Recorded {
        steps: Arc<std::sync::Mutex<String>>,
        step: char,
    }

    impl Recorded {
        fn record(&self) {
            self.steps.lock().expect("the steps").push(self.step);
        }
    }

    impl Withdrawable for Recorded {
        fn withdraw(&self) -> Result<(), String> {
            self.record();
            Err(format!("{} refused", self.step))
        }
    }

    impl HandedBack for Recorded {
        fn release(&self) {
            self.record();
        }
    }

    #[test]
    fn a_scope_is_handed_back_only_once_every_offer_was_withdrawn() {
        let steps = Arc::new(std::sync::Mutex::new(String::new()));
        let recorded = |step| Recorded {
            steps: steps.clone(),
            step,
        };
        let mut opened = OpenedScope {
            offers: vec![recorded('w'), recorded('w')],
            scope: Some(recorded('r')),
            revisions: Vec::new(),
        };
        let failures = opened.release();
        assert_eq!(*steps.lock().expect("the steps"), "wwr");
        assert_eq!(
            failures.len(),
            2,
            "a refused withdrawal never stops the next"
        );
    }
}
