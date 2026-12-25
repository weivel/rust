//! What a host has the text a library carries its contracts in read by, and what it is held to while it loads.

use std::ffi::CStr;

use super::declaration::LibraryDeclaration;
use crate::core::{Answer, DescribedDefinition};

/// Reads what describes a definition, for a host, which reads none of it itself: the standard's functions, as
/// [`crate::standard::StandardContractsReader`] runs them. Each refusal is an [`Answer::Mistake`], and memory running
/// out the core's own `OUT_OF_MEMORY` refusal.
pub trait ContractsReader: Send + Sync {
    /// Reads the text a library's `describedBy` answered, which lives while the library is open.
    fn read(&self, text: &CStr) -> Result<Box<dyn LibraryContracts>, Answer>;

    /// Checks one description that no text holds: a definition made at run time crosses beside its own.
    fn check_description(&self, described: &DescribedDefinition) -> Result<(), Answer>;
}

/// The contracts of one library's text, read. A host keeps them for as long as the library is open, so every address
/// one answers stays valid while anything of the library can be called.
pub trait LibraryContracts: Send + Sync {
    /// Whether `declaration` and the text say the same, answering why not.
    fn check(&self, declaration: &LibraryDeclaration) -> Result<(), Answer>;

    /// Whether each definition the library answered is the one its text describes: `definitions` holds the address each
    /// of the declaration's services answered, in their order, 0 for NULL and for a service of bytes functions.
    fn check_definitions(
        &self,
        declaration: &LibraryDeclaration,
        definitions: &[usize],
    ) -> Result<(), Answer>;

    /// The contract `id` names, or none.
    fn named(&self, id: &str) -> Option<ReadLibraryContract>;
}

/// One contract of a library's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadLibraryContract {
    /// The contract's id.
    pub id: String,
    /// Its revision.
    pub revision: u32,
    /// The symbol answering its definition, for one the library serves itself.
    pub answered_by: Option<String>,
    /// The address of its `weivel_standard_description`, valid as long as the contracts it was read with are kept.
    pub description: usize,
}
