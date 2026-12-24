//! Definitions bound from the description their C library answers, so a Rust plugin calls a library that ships no
//! Rust source: every struct laid out by this platform's rules and held against the description at the load, one plan
//! per operation built then, and each call made from those plans through the standard's calls.

#[forbid(unsafe_code)]
pub(crate) mod abi;
mod beside;
pub(crate) mod calls;
pub(crate) mod closures;
mod definition;
#[forbid(unsafe_code)]
mod described;
#[forbid(unsafe_code)]
mod enums;
mod handed;
#[forbid(unsafe_code)]
mod holdings;
mod invoke;
#[forbid(unsafe_code)]
mod layouts;
#[forbid(unsafe_code)]
mod members;
mod memory;
mod native;
mod operations;
mod read;
mod reader;
mod served;
#[forbid(unsafe_code)]
mod stack;
#[forbid(unsafe_code)]
mod value;
mod write;

pub use beside::{UnboundDefinition, UnboundRefusal};
pub use definition::BoundDefinition;
pub(crate) use definition::{
    WeakBoundDefinition, bind_described, bind_described_carried, contract_of, revision_at,
};
pub use handed::{HandedDefinition, HandedOperation, HandedOperations};
pub use holdings::DescribedHandle;
pub(crate) use holdings::{CarriedScope, Holdings, Mapping, MappingHold, RemoteMapping, ScopeCall};
pub(crate) use layouts::Layouts;
pub(crate) use native::NativeContract;
pub use value::{
    Answers, CallStatus, DescribedAnswer, DescribedCallError, Inputs, Members, MembersIter,
    NoJsonForm, Tree, TreeDefinition, Value,
};
