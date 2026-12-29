//! A definition a caller hands an operation as an input, made in Rust: its struct laid out by the description nested
//! for it by the standard's closures, its context the definition itself, and each of its operations a Rust closure,
//! so a C provider calls back into Rust with no source of the caller's.

use std::any::Any;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::abi::{RETURNS_STATUS, ROLE_INPUT};
use super::closures::MadeDefinition;
use super::definition::{Binding, BoundDefinition, Environment};
use super::described::{Operation, Parameter};
use super::holdings::{Holdings, Mapping};
use super::memory::put;
use super::read::{Answering, Reader};
use super::value::{DescribedCallError, Members, Value};
use crate::core::{STATUS_OK, STATUS_OUTCOME_UNKNOWN, STATUS_REFUSED};

/// One operation of a handed definition: it is handed the operation's inputs by parameter name, the context left out,
/// and answers OK, or `Err` with the `weivel_status` it answers instead. One that panics is answered as
/// OUTCOME_UNKNOWN, since it may have done part of its work.
pub type HandedOperation = Arc<dyn Fn(&Members) -> Result<(), i32> + Send + Sync>;

/// The operations a handed definition offers, each by the name its description gives it; one it leaves out is NULL in
/// the struct, which its provider reads as not offered.
#[derive(Clone, Default)]
pub struct HandedOperations {
    operations: BTreeMap<String, HandedOperation>,
}

impl HandedOperations {
    /// No operations.
    pub fn new() -> HandedOperations {
        HandedOperations::default()
    }

    /// These operations and `operation` under `name`.
    pub fn with(
        mut self,
        name: impl Into<String>,
        operation: impl Fn(&Members) -> Result<(), i32> + Send + Sync + 'static,
    ) -> HandedOperations {
        self.operations.insert(name.into(), Arc::new(operation));
        self
    }
}

/// One operation as its closure calls it: the parameters after the context, and the closure.
struct Planned {
    parameters: Vec<Parameter>,
    operation: HandedOperation,
}

/// What a handed definition's context points at, each operation's plan at its index in the description.
struct HandedState {
    binding: Arc<Binding>,
    operations: Vec<Option<Planned>>,
}

/// A definition made in Rust, handed to an operation that takes one as an input. The operation borrows it for the call
/// and its provider copies what it keeps, so only its context, this value, must outlive the provider's later calls:
/// the caller keeps it, or a clone of it, until whatever the provider answered for it has been released. Cloning it
/// shares it.
#[derive(Clone)]
pub struct HandedDefinition {
    binding: Arc<Binding>,
    /// The standard's closures it is made of, each handing its call to what the context points at.
    made: Arc<MadeDefinition>,
    /// What its context points into, held only so it outlives every call through the struct.
    _context: Arc<dyn Any + Send + Sync>,
}

impl fmt::Debug for HandedDefinition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "HandedDefinition({})", self.name())
    }
}

impl PartialEq for HandedDefinition {
    fn eq(&self, other: &HandedDefinition) -> bool {
        Arc::ptr_eq(&self.made, &other.made)
    }
}

impl HandedDefinition {
    /// Makes the struct `binding`'s description describes, each of `operations` answered by its closure and every
    /// other operation NULL, refusing an operation the description does not list as answering a status, or one taking
    /// what a handed operation does not read.
    pub(super) fn build(
        binding: &Arc<Binding>,
        operations: HandedOperations,
    ) -> Result<HandedDefinition, String> {
        let description = binding.description();
        let definition = &description.definition;
        if let Some(unknown) = operations.operations.keys().find(|name| {
            !description
                .operations
                .iter()
                .any(|operation| &operation.name == *name && operation.returns == RETURNS_STATUS)
        }) {
            return Err(format!("{definition} has no operation {unknown}"));
        }
        let mut planned = Vec::with_capacity(description.operations.len());
        for operation in &description.operations {
            planned.push(match operations.operations.get(&operation.name) {
                Some(closure) => Some(plan(definition, operation, closure.clone())?),
                None => None,
            });
        }
        let state = Arc::new(HandedState {
            binding: binding.clone(),
            operations: planned,
        });
        // SAFETY: the description is the binding's checked one, which the handed definition keeps alive with the state.
        let made = unsafe {
            MadeDefinition::make(description.address, answer, Arc::as_ptr(&state).cast())
        }?;
        for (operation, plan) in description.operations.iter().zip(&state.operations) {
            if plan.is_none() {
                // SAFETY: the made struct is laid out by the description, so the operation's member lies inside it.
                unsafe { put(made.address() + operation.offset, 0) };
            }
        }
        Ok(HandedDefinition::made(binding.clone(), state, made))
    }

    /// The definition `made` from `binding`'s description, whose context points into `context`.
    pub(super) fn made(
        binding: Arc<Binding>,
        context: Arc<dyn Any + Send + Sync>,
        made: MadeDefinition,
    ) -> HandedDefinition {
        HandedDefinition {
            binding,
            made: Arc::new(made),
            _context: context,
        }
    }

    /// The struct it is, as its description names it.
    pub fn name(&self) -> &str {
        &self.binding.description().definition
    }

    /// Binds it as a C caller sees it, so Rust calls it through its struct as a provider handed it would; the bound
    /// definition keeps it alive.
    pub fn bound(&self) -> Result<BoundDefinition, DescribedCallError> {
        let environment = Environment {
            mapping: Mapping::Unowned,
            holdings: Holdings::of_a_library(),
            scope: None,
        };
        self.binding
            .bind(self.address(), environment)
            .map(|bound| bound.keeping(Arc::new(self.clone())))
            .map_err(|detail| DescribedCallError::mistake(self.name(), detail))
    }

    /// The address of its struct, which an operation taking it is handed.
    pub(crate) fn address(&self) -> usize {
        self.made.address()
    }

    /// The address of the description its struct is laid out by.
    pub(crate) fn description_address(&self) -> usize {
        self.binding.description().address
    }
}

fn plan(
    definition: &str,
    operation: &Operation,
    closure: HandedOperation,
) -> Result<Planned, String> {
    let parameters: Vec<Parameter> = operation.parameters.iter().skip(1).cloned().collect();
    if let Some(unread) = parameters
        .iter()
        .find(|parameter| parameter.role != ROLE_INPUT)
    {
        return Err(format!(
            "{definition}'s {} takes {}, which a handed operation does not read: it reads inputs only",
            operation.name, unread.name
        ));
    }
    Ok(Planned {
        parameters,
        operation: closure,
    })
}

/// What reading a handed operation's input makes of a handle or a definition a struct carries: neither is read.
struct NothingCarried;

impl Answering for NothingCarried {
    fn handle(&mut self, _: usize, _: &str, _: Option<&str>) -> Value {
        Value::NoValue
    }

    fn definition(&mut self, _: usize, type_name: &str) -> Result<Value, String> {
        Err(format!(
            "a handed operation's input carries a {type_name}, which it does not read"
        ))
    }

    fn described_beside(&mut self, _: usize, _: usize) -> Value {
        Value::NoValue
    }
}

/// The parameters counting another, which the inputs handed to an operation leave out.
fn is_count(parameters: &[Parameter], parameter: &Parameter) -> bool {
    parameters
        .iter()
        .any(|other| other.count.as_deref() == Some(&*parameter.name))
}

/// The inputs `planned` takes, read by name from the places `arguments` point at.
///
/// # Safety
/// `arguments` are one pointer per parameter after the context, each at its value, valid for the call.
unsafe fn inputs_of(
    binding: &Binding,
    planned: &Planned,
    arguments: *mut *mut c_void,
) -> Result<Members, String> {
    let parameters = &planned.parameters;
    // SAFETY: as the caller promised.
    let places: Vec<usize> = (0..parameters.len())
        .map(|at| unsafe { *arguments.add(at) } as usize)
        .collect();
    let mut answering = NothingCarried;
    let mut reader = Reader {
        layouts: binding.layouts(),
        answering: &mut answering,
    };
    let mut inputs = Members::with_capacity(parameters.len());
    for (parameter, place) in parameters.iter().zip(&places) {
        if is_count(parameters, parameter) {
            continue;
        }
        let count = parameter.count.as_deref().map_or(0, |counted| {
            parameters
                .iter()
                .zip(&places)
                .find(|(counting, _)| *counting.name == *counted)
                // SAFETY: a count is a SIZE input, which its place holds.
                .map_or(0, |(_, place)| unsafe {
                    (*place as *const usize).read_unaligned()
                })
        });
        // SAFETY: as the caller promised.
        if let Some(value) = unsafe { reader.input(parameter, *place, count) }? {
            inputs.insert(parameter.name.clone(), value);
        }
    }
    Ok(inputs)
}

/// Answers one call of the handed operation at `operation` with the inputs `arguments` point at.
///
/// # Safety
/// `context` is the state a [`HandedDefinition`] was made with, which its holder keeps alive across the call, and
/// `arguments` are the call's, as the standard's closures hand them.
unsafe extern "C" fn answer(
    context: *mut c_void,
    operation: usize,
    arguments: *mut *mut c_void,
) -> i32 {
    let state = context.cast_const().cast::<HandedState>();
    // SAFETY: the context lives across the call, as the caller promised; the count taken here keeps it alive past a
    // release the operation itself makes.
    let state = unsafe {
        Arc::increment_strong_count(state);
        Arc::from_raw(state)
    };
    let Some(Some(planned)) = state.operations.get(operation) else {
        return STATUS_REFUSED;
    };
    // SAFETY: as the caller promised.
    let Ok(inputs) = (unsafe { inputs_of(&state.binding, planned, arguments) }) else {
        return STATUS_REFUSED;
    };
    let closure = planned.operation.clone();
    match catch_unwind(AssertUnwindSafe(|| closure(&inputs))) {
        Ok(Ok(())) => STATUS_OK,
        Ok(Err(status)) => status,
        Err(_) => STATUS_OUTCOME_UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::Arc;

    use super::{HandedState, Members, answer, plan};
    use crate::core::{STATUS_OK, STATUS_OUTCOME_UNKNOWN, STATUS_REFUSED};
    use crate::host::description::abi::{KIND_CONTEXT, RETURNS_STATUS, ROLE_INPUT};
    use crate::host::description::definition::Binding;
    use crate::host::description::described::{Description, Operation, Parameter};
    use crate::host::description::holdings::{Holdings, Mapping};

    /// What a C caller is told of a handed `hear` that ends as `ended`.
    fn told(ended: fn(&Members) -> Result<(), i32>) -> i32 {
        let hear = Operation {
            name: "hear".to_owned(),
            offset: 0,
            returns: RETURNS_STATUS,
            parameters: vec![Parameter {
                name: "context".into(),
                kind: KIND_CONTEXT,
                role: ROLE_INPUT,
                element: 0,
                type_name: None,
                count: None,
                release: None,
            }],
        };
        let planned = plan("listener", &hear, Arc::new(ended)).expect("it reads inputs only");
        let description = Description {
            revision: 0,
            address: 0,
            definition: "listener".to_owned(),
            types: Vec::new(),
            enums: Vec::new(),
            operations: vec![hear],
            blocking: Vec::new(),
            cancelled: Vec::new(),
            cancelling: Vec::new(),
            definitions: Vec::new(),
        };
        let state = Arc::new(HandedState {
            binding: Binding::new(description, &Mapping::Unowned, &Holdings::of_a_library())
                .expect("the listener binds"),
            operations: vec![Some(planned)],
        });
        let mut arguments: [*mut c_void; 0] = [];
        // SAFETY: the state lives across the call, and the operation takes no argument.
        unsafe {
            answer(
                Arc::as_ptr(&state).cast_mut().cast(),
                0,
                arguments.as_mut_ptr(),
            )
        }
    }

    #[test]
    fn a_handed_operation_that_panicked_may_have_done_its_work() {
        assert_eq!(told(|_| panic!("half way")), STATUS_OUTCOME_UNKNOWN);
        assert_eq!(told(|_| Err(STATUS_REFUSED)), STATUS_REFUSED);
        assert_eq!(told(|_| Ok(())), STATUS_OK);
    }
}
