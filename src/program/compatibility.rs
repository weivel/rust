//! What a plugin is offered compared with what it was built with, before it is activated.

use super::options::ProgramLog;
use crate::context::{RUST_CONTRACT, RUST_CONTRACT_REVISION};
use crate::core::{Answer, ContractRevision, Handle, Manifest, Offers};
use crate::host::{Host, LoadedLibrary};
use crate::standard::Standard;

/// What every plugin of a run is offered: the language's own contract, the events' and every service `libraries` offer
/// plugins, at the revision each declaration states.
pub(super) fn offers_of(standard: &Standard, libraries: &[LoadedLibrary]) -> Vec<ContractRevision> {
    let ids = standard.service_ids();
    let withheld = [&ids.host, &ids.scope, &ids.events];
    let declared = libraries
        .iter()
        .flat_map(|library| &library.declaration().services)
        .filter(|service| !withheld.contains(&&service.id))
        .map(|service| ContractRevision {
            id: service.id.clone(),
            revision: service.revision,
        });
    let own = [
        (RUST_CONTRACT, RUST_CONTRACT_REVISION),
        (ids.events.as_str(), standard.events().revision()),
    ];
    own.into_iter()
        .filter(|(_, revision)| *revision > 0)
        .map(|(id, revision)| ContractRevision {
            id: id.to_owned(),
            revision,
        })
        .chain(declared)
        .collect()
}

/// Asks the core whether `plugin` can be given what it was built with, offered `contracts`, or answers why not. A service
/// it only wishes for that is offered at an earlier revision is withheld from it and logged.
pub(super) fn judged(
    host: &Host,
    plugin: Handle,
    manifest: &Manifest,
    contracts: Vec<ContractRevision>,
    log: &ProgramLog,
) -> Result<(), String> {
    let uncompared =
        |answer: Answer| format!("what it was built with could not be compared: {answer}");
    let offers = Offers {
        contracts,
        complete: false,
    };
    let support = host.supports(manifest, &offers).map_err(uncompared)?;
    if !support.supported {
        return Err(support.refusal.detail);
    }
    let consumes = |id: &str| manifest.services_consumed.iter().any(|want| want.id == id);
    for shortfall in support.shortfalls {
        if shortfall.offered == 0 || !consumes(&shortfall.id) {
            continue;
        }
        host.withhold_from_plugin(plugin, &shortfall.id)
            .map_err(uncompared)?;
        log.warn(format!(
            "{} runs without {}: it was built with revision {} and revision {} is offered",
            manifest.import_name, shortfall.id, shortfall.built_with, shortfall.offered
        ));
    }
    Ok(())
}
