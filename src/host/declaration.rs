//! A library's declaration as a value, and what of one is the caller's mistake before anything is opened.

use std::collections::HashSet;

/// One declared function: opaque bytes in and opaque bytes out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFunction {
    /// The name a plugin calls it by.
    pub name: String,
    /// The exported C symbol that implements it.
    pub symbol: String,
    /// The facts of the calling process it reads, as `weivel_standard_context_fact` bits; 0 for none.
    pub context: u32,
}

/// One declared service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryServiceDeclaration {
    /// The service id plugins request.
    pub id: String,
    /// Its bytes functions; none for a service of one definition, which the library's text describes.
    pub functions: Vec<LibraryFunction>,
    /// The revision of its contract the library serves, from 1.
    pub revision: u32,
    /// Whether the library offers it to the host that loads it and to no plugin.
    pub host_only: bool,
}

/// A contract the library publishes for plugins to implement under a capability, described in the library's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryContract {
    /// The capability id a plugin implementing the contract provides.
    pub capability: String,
    /// The revision of the contract the library publishes, from 1.
    pub revision: u32,
}

/// A contract whose definitions are made for each plugin while a host runs, described in the library's text. The host
/// compares it with the text and offers it to nobody: whoever opens a plugin's scope does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryMadeAtRunTime {
    /// The contract's id.
    pub id: String,
    /// The revision of the contract the library makes, from 1.
    pub revision: u32,
}

/// A library's declaration, as the standard reads it or the caller builds it. It names no path: the caller hands
/// the library's path beside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryDeclaration {
    /// The name plugins import it by.
    pub import_name: String,
    /// Its version.
    pub version: String,
    /// The symbol that frees what its bytes functions answer; `None` when every service is a definition.
    pub release: Option<String>,
    /// The services its functions offer.
    pub services: Vec<LibraryServiceDeclaration>,
    /// The contracts it publishes; the host keeps them on the declaration and binds nothing from them.
    pub contracts: Vec<LibraryContract>,
    /// The contracts whose definitions it makes at run time.
    pub made_at_run_time: Vec<LibraryMadeAtRunTime>,
    /// The symbol answering the text every definition and contract is described in; `None` when it has neither.
    pub described_by: Option<String>,
}

impl LibraryServiceDeclaration {
    /// Whether the service is one definition, not bytes functions.
    pub fn is_a_definition(&self) -> bool {
        self.functions.is_empty()
    }
}

impl LibraryDeclaration {
    /// Every contract the library's text is held to: its definitions', the published ones and those made at run time,
    /// each with its revision.
    fn described(&self) -> impl Iterator<Item = (&str, u32)> {
        let definitions = self
            .services
            .iter()
            .filter(|service| service.is_a_definition())
            .map(|service| (service.id.as_str(), service.revision));
        let published = self
            .contracts
            .iter()
            .map(|contract| (contract.capability.as_str(), contract.revision));
        let made = self
            .made_at_run_time
            .iter()
            .map(|made| (made.id.as_str(), made.revision));
        definitions.chain(published).chain(made)
    }
}

/// What of `declaration` is the caller's mistake, found before anything is opened: a declaration that lists nothing, one
/// of definitions or contracts naming no text or of neither naming one, which the standard's reader refuses too, so a
/// declaration the caller builds cannot load what a read one never could; an id listed twice; a function name a service
/// lists twice; a bytes function in a library with no release symbol; or a service or contract of no revision.
pub(super) fn mistake_in(declaration: &LibraryDeclaration) -> Option<String> {
    let name = &declaration.import_name;
    let bytes_services = || {
        declaration
            .services
            .iter()
            .filter(|service| !service.is_a_definition())
    };
    if declaration.services.is_empty() && declaration.described().next().is_none() {
        return Some(format!(
            "the library {name} declares neither a service nor a contract"
        ));
    }
    let unrevised = bytes_services()
        .map(|service| (service.id.as_str(), service.revision))
        .chain(declaration.described())
        .find(|(_, revision)| *revision == 0);
    if let Some((id, _)) = unrevised {
        return Some(format!("the declaration states no revision of {id}"));
    }
    match (declaration.described().next(), &declaration.described_by) {
        (Some((id, _)), None) => {
            return Some(format!(
                "the library {name} declares {id} and names no text that describes it"
            ));
        }
        (None, Some(symbol)) => {
            return Some(format!(
                "the library {name} names the text {symbol} and declares nothing it could describe"
            ));
        }
        _ => {}
    }
    if let (Some(service), None) = (bytes_services().next(), &declaration.release) {
        return Some(format!(
            "the service {} declares a bytes function, and the library {name} declares no release symbol to free what \
             it answers",
            service.id
        ));
    }
    listed_twice(declaration)
}

fn listed_twice(declaration: &LibraryDeclaration) -> Option<String> {
    let mut ids = HashSet::new();
    for service in &declaration.services {
        let id = service.id.as_str();
        if !ids.insert(id) {
            return Some(format!("the declaration lists the service id {id} twice"));
        }
        let mut names = HashSet::new();
        let repeated = service
            .functions
            .iter()
            .find(|function| !names.insert(function.name.as_str()));
        if let Some(function) = repeated {
            return Some(format!(
                "the service {id} lists the function {} twice",
                function.name
            ));
        }
    }
    None
}
