//! A definition a caller hands an operation as an input, made in Rust: its struct laid out by the description nested
//! for it, its context the definition itself, and each of its operations a closure reached through an `extern "C"`
//! trampoline, so a C provider calls back into Rust with no source of the caller's.

use std::any::Any;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::abi::{
    KIND_CONTEXT, KIND_I64, KIND_POINTER, KIND_SIZE, KIND_STRUCT, KIND_TEXT, KIND_U32, KIND_U64,
    RETURNS_STATUS, ROLE_INPUT,
};
use super::definition::{Binding, BoundDefinition, Environment};
use super::described::{Operation, Parameter};
use super::holdings::{Holdings, Mapping};
use super::memory::{Block, put, text_at};
use super::read::{Answering, Reader};
use super::value::{DescribedCallError, Members, Value};
use crate::core::{STATUS_OK, STATUS_REFUSED};

/// One operation of a handed definition: it is handed the operation's inputs by parameter name, the context left out,
/// and answers OK, or `Err` with the `weivel_status` it answers instead. What it panics with is answered as REFUSED.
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

/// The most operations a handed definition may offer, each reached through a trampoline of its own.
const MOST_HANDED_OPERATIONS: usize = 8;

/// The most inputs after the context a handed operation may take, each passed in one 64-bit word.
const MOST_HANDED_INPUTS: usize = 6;

/// One operation as its trampoline calls it: the inputs it reads, in order, and the closure.
struct Planned {
    parameters: Vec<Parameter>,
    operation: HandedOperation,
}

/// What a handed definition's context points at.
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
    /// What its context points into, held only so it outlives every call through the struct.
    _context: Arc<dyn Any + Send + Sync>,
    block: Arc<Block>,
}

impl fmt::Debug for HandedDefinition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "HandedDefinition({})", self.name())
    }
}

impl PartialEq for HandedDefinition {
    fn eq(&self, other: &HandedDefinition) -> bool {
        Arc::ptr_eq(&self.block, &other.block)
    }
}

impl HandedDefinition {
    /// Lays out the struct `binding`'s description describes, with each of `operations` behind a trampoline, refusing an
    /// operation the description does not list or one this binding cannot answer.
    pub(super) fn build(
        binding: &Arc<Binding>,
        operations: HandedOperations,
    ) -> Result<HandedDefinition, String> {
        let description = binding.description();
        let definition = &description.definition;
        let laid_out = binding
            .layouts()
            .laid_out(Some(definition))
            .ok_or_else(|| {
                format!("the description of {definition} describes no struct {definition}")
            })?;
        let answering: Vec<&Operation> = description
            .operations
            .iter()
            .filter(|operation| operation.returns == RETURNS_STATUS)
            .collect();
        if let Some(unknown) = operations
            .operations
            .keys()
            .find(|name| !answering.iter().any(|operation| &operation.name == *name))
        {
            return Err(format!("{definition} has no operation {unknown}"));
        }
        if answering.len() > MOST_HANDED_OPERATIONS {
            return Err(format!(
                "{definition} has {} operations, beyond the {MOST_HANDED_OPERATIONS} a handed definition offers",
                answering.len()
            ));
        }
        let mut planned = Vec::new();
        for operation in &answering {
            planned.push(match operations.operations.get(&operation.name) {
                Some(closure) => Some(plan(definition, operation, closure.clone())?),
                None => None,
            });
        }
        let state = Arc::new(HandedState {
            binding: binding.clone(),
            operations: planned,
        });
        let block = Block::zeroed(laid_out.described.size);
        let address = block.address();
        // SAFETY: the block holds the whole struct, and every offset the layout checked lies inside it.
        unsafe {
            if let Some(size) = laid_out.leading_size {
                put(address, size);
            }
            if let Some(context) = laid_out
                .described
                .members
                .iter()
                .find(|member| member.kind == KIND_CONTEXT)
            {
                put(address + context.offset, Arc::as_ptr(&state) as usize);
            }
            for (index, operation) in answering.iter().enumerate() {
                if let Some(planned) = &state.operations[index] {
                    put(
                        address + operation.offset,
                        trampoline(index, planned.parameters.len()),
                    );
                }
            }
        }
        Ok(HandedDefinition::laid_out(binding.clone(), state, block))
    }

    /// The definition laid out in `block` by `binding`'s description, whose context points into `context`.
    pub(super) fn laid_out(
        binding: Arc<Binding>,
        context: Arc<dyn Any + Send + Sync>,
        block: Block,
    ) -> HandedDefinition {
        HandedDefinition {
            binding,
            _context: context,
            block: Arc::new(block),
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
        self.block.address()
    }

    /// The address of the description its struct is laid out by.
    pub(crate) fn description_address(&self) -> usize {
        self.binding.description().address
    }
}

/// Whether a handed operation reads an input of `parameter`'s kind from the one word it is passed in.
fn reads_from_a_word(parameter: &Parameter) -> bool {
    match parameter.kind {
        KIND_U32 | KIND_U64 | KIND_I64 | KIND_SIZE | KIND_TEXT => true,
        KIND_POINTER => parameter.element == KIND_STRUCT,
        _ => false,
    }
}

fn plan(
    definition: &str,
    operation: &Operation,
    closure: HandedOperation,
) -> Result<Planned, String> {
    let parameters: Vec<Parameter> = operation.parameters.iter().skip(1).cloned().collect();
    if parameters.len() > MOST_HANDED_INPUTS {
        return Err(format!(
            "{definition}'s {} takes {} parameters after its context, beyond the {MOST_HANDED_INPUTS} a handed \
             operation takes",
            operation.name,
            parameters.len()
        ));
    }
    if let Some(unread) = parameters
        .iter()
        .find(|parameter| parameter.role != ROLE_INPUT || !reads_from_a_word(parameter))
    {
        return Err(format!(
            "{definition}'s {} takes {}, which a handed operation does not read: it reads inputs only, each a \
             scalar but a double, a text or a pointer to a struct",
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

/// The input `parameter` passed in `word`, as its kind reads.
///
/// # Safety
/// `word` is what the provider passed for `parameter`, valid for the call.
unsafe fn input_of(
    binding: &Binding,
    parameter: &Parameter,
    word: u64,
) -> Result<Option<Value>, String> {
    Ok(match parameter.kind {
        KIND_U32 => Some(Value::U32(word as u32)),
        KIND_U64 => Some(Value::U64(word)),
        KIND_I64 => Some(Value::I64(word as i64)),
        KIND_SIZE => Some(Value::Size(word as usize)),
        // SAFETY: as the caller promised.
        KIND_TEXT => Some(Value::Text(unsafe { text_at(word as usize) }?)),
        _ if word == 0 => None,
        _ => {
            let mut answering = NothingCarried;
            let mut reader = Reader {
                layouts: binding.layouts(),
                answering: &mut answering,
            };
            reader.answer(parameter, word as usize)?
        }
    })
}

/// Answers one call of the handed operation at `index` with the `words` its provider passed after the context.
///
/// # Safety
/// `context` is the context a [`HandedDefinition`] put in its struct, which its caller keeps alive across the call, and
/// `words` are the inputs that operation takes.
unsafe fn answer(context: *const c_void, index: usize, words: &[u64]) -> i32 {
    let state = context.cast::<HandedState>();
    // SAFETY: the context lives across the call, as the caller promised; the count taken here keeps it alive past a
    // release the operation itself makes.
    let state = unsafe {
        Arc::increment_strong_count(state);
        Arc::from_raw(state)
    };
    let Some(Some(planned)) = state.operations.get(index) else {
        return STATUS_REFUSED;
    };
    let mut inputs = Members::with_capacity(words.len());
    for (parameter, word) in planned.parameters.iter().zip(words) {
        // SAFETY: each word is the input of its parameter, as the caller promised.
        match unsafe { input_of(&state.binding, parameter, *word) } {
            Ok(Some(value)) => {
                inputs.insert(parameter.name.clone(), value);
            }
            Ok(None) => {}
            Err(_) => return STATUS_REFUSED,
        }
    }
    let operation = planned.operation.clone();
    match catch_unwind(AssertUnwindSafe(|| operation(&inputs))) {
        Ok(Ok(())) => STATUS_OK,
        Ok(Err(status)) => status,
        Err(_) => STATUS_REFUSED,
    }
}

macro_rules! trampolines {
    ($($name:ident ($($word:ident),*);)*) => {
        $(
            unsafe extern "C" fn $name<const INDEX: usize>(context: *const c_void $(, $word: u64)*) -> i32 {
                // SAFETY: a provider calls this through the struct a handed definition laid out, with the context it
                // put there and the inputs its operation takes.
                unsafe { answer(context, INDEX, &[$($word),*]) }
            }
        )*
    };
}

trampolines! {
    takes_none();
    takes_one(first);
    takes_two(first, second);
    takes_three(first, second, third);
    takes_four(first, second, third, fourth);
    takes_five(first, second, third, fourth, fifth);
    takes_six(first, second, third, fourth, fifth, sixth);
}

macro_rules! by_index {
    ($function:ident, $index:expr) => {
        match $index {
            0 => $function::<0> as *const () as usize,
            1 => $function::<1> as *const () as usize,
            2 => $function::<2> as *const () as usize,
            3 => $function::<3> as *const () as usize,
            4 => $function::<4> as *const () as usize,
            5 => $function::<5> as *const () as usize,
            6 => $function::<6> as *const () as usize,
            _ => $function::<7> as *const () as usize,
        }
    };
}

/// The trampoline of the operation at `index` taking `inputs` words after its context.
fn trampoline(index: usize, inputs: usize) -> usize {
    match inputs {
        0 => by_index!(takes_none, index),
        1 => by_index!(takes_one, index),
        2 => by_index!(takes_two, index),
        3 => by_index!(takes_three, index),
        4 => by_index!(takes_four, index),
        5 => by_index!(takes_five, index),
        _ => by_index!(takes_six, index),
    }
}
