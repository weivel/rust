//! Registers plugins written in Rust, activates, verifies and releases them, offers host services, loads libraries
//! as host services, loads plugins across the plugin seam, and destroys them with the core, as the core's
//! `docs/contract/host.md` asks of a language's `host` module.
//!
//! [`Host::register`] registers a plugin from a manifest value and an [`Entry`]; [`Host::activate`] asks the core for
//! the plan and starts each plugin in its order without waiting for one before the next; [`Host::verify`],
//! [`Host::release`] and [`Host::destroy`] follow the contract's order of a verification, a release and a destroy.
//! [`Host::register_host_service`] offers a service of the host's own, [`Host::load_library`] a library's services,
//! each definition as the [`BoundDefinition`] bound from what the library's text says of it, and [`Host::load_entry`] a plugin
//! built as a library of its own, reached through the plugin seam's C tables.

#[forbid(unsafe_code)]
mod activation;
#[forbid(unsafe_code)]
mod contracts;
#[forbid(unsafe_code)]
mod declaration;
pub(crate) mod description;
#[forbid(unsafe_code)]
mod disk;
#[forbid(unsafe_code)]
mod entry;
#[forbid(unsafe_code)]
mod libraries;
#[forbid(unsafe_code)]
mod methods;
#[forbid(unsafe_code)]
mod offers;
#[forbid(unsafe_code)]
mod release;
mod seam;
#[forbid(unsafe_code)]
mod services;
#[forbid(unsafe_code)]
mod state;

pub use crate::core::{DescribedDefinition, LibraryBytes};
pub use contracts::{ContractsReader, LibraryContracts, ReadLibraryContract};
pub use declaration::{
    LibraryContract, LibraryDeclaration, LibraryFunction, LibraryMadeAtRunTime,
    LibraryServiceDeclaration,
};
pub use description::{
    Answers, BoundDefinition, CallStatus, DescribedAnswer, DescribedCallError, DescribedHandle,
    HandedDefinition, HandedOperation, HandedOperations, Inputs, Members, MembersIter, NoJsonForm,
    Tree, TreeDefinition, UnboundDefinition, UnboundRefusal, Value,
};
pub(crate) use description::{
    CarriedScope, Holdings, Layouts, Mapping, NativeContract, abi as description_abi,
    bind_described_carried, revision_at,
};
pub use entry::{
    Activation, ActivationState, Entry, Finished, HostOptions, HostScheduler, Outcome,
};
pub use libraries::{LibraryAnswer, LibraryService, LibraryServiceFunction, LoadedLibrary};
pub use methods::{Method, MethodFailure, MethodResult, Methods, methods_of};
pub use offers::PluginOffer;
pub use seam::{
    DEFAULT_ENTRY_SYMBOL, SeamAnswer, SeamAnswered, SeamCapacity, SeamCompletion, SeamContext,
    SeamEntry, SeamEvent, SeamManifest, SeamNumber, SeamOffer, SeamRefusal, SeamText, SeamTexts,
    SeamWant, SeamWantLimits, plugin_thread, seam_entry,
};
pub(crate) use seam::{await_the_retired, is_held_by_a_plugins_library, what_plugins_left};
pub use services::HostService;
pub use state::Host;
