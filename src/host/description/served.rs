//! A definition laid out in C from [`Methods`]: its struct laid out by the description nested for it, its context the
//! served state, and each operation a trampoline that hands the operation's arguments, laid out as the wire engine hands
//! a HOST_NATIVE provider a call, to the contract's server, so a method answers the definition's operations, answers
//! and refusals included, exactly as it answers a provider's served across.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::abi::{KIND_CONTEXT, KIND_F64, RETURNS_STATUS};
use super::definition::Binding;
use super::handed::HandedDefinition;
use super::memory::{Block, put};
use super::native::NativeContract;
use crate::core::STATUS_REFUSED;
use crate::host::Methods;

/// The most operations a definition served from methods may have, releases among them, each reached through a
/// trampoline of its own.
const MOST_SERVED_OPERATIONS: usize = 16;

/// The most parameters after the context a served operation may take, each passed in one 64-bit word.
const MOST_SERVED_PARAMETERS: usize = 6;

/// What a served definition's context points at.
struct ServedState {
    contract: NativeContract,
    methods: Methods,
}

/// Lays out the struct `binding`'s description describes, each operation answered by the method of its name in
/// `methods`, refusing a description with more operations or parameters than a trampoline takes, or one passing a
/// `double`, which no 64-bit word carries.
pub(super) fn served(binding: &Arc<Binding>, methods: Methods) -> Result<HandedDefinition, String> {
    let description = binding.description();
    let definition = &description.definition;
    let laid_out = binding
        .layouts()
        .laid_out(Some(definition))
        .ok_or_else(|| {
            format!("the description of {definition} describes no struct {definition}")
        })?;
    if description.operations.len() > MOST_SERVED_OPERATIONS {
        return Err(format!(
            "{definition} has {} operations, beyond the {MOST_SERVED_OPERATIONS} a definition served from methods \
             offers",
            description.operations.len()
        ));
    }
    for operation in &description.operations {
        let parameters = &operation.parameters[1.min(operation.parameters.len())..];
        if parameters.len() > MOST_SERVED_PARAMETERS
            || parameters
                .iter()
                .any(|parameter| parameter.kind == KIND_F64)
        {
            return Err(format!(
                "{definition}'s {} takes what a definition served from methods does not: at most \
                 {MOST_SERVED_PARAMETERS} parameters after its context, none a double",
                operation.name
            ));
        }
    }
    let state = Arc::new(ServedState {
        contract: NativeContract::of_binding(binding.clone()),
        methods,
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
        for (index, operation) in description.operations.iter().enumerate() {
            let parameters = operation.parameters.len().saturating_sub(1);
            put(address + operation.offset, trampoline(index, parameters));
        }
    }
    Ok(HandedDefinition::laid_out(binding.clone(), state, block))
}

/// Serves one call of the operation at `index` with the `words` its caller passed after the context: a status-answering
/// one through the contract's server, which answers its status, a release through the contract's release.
///
/// # Safety
/// `context` is the context [`served`] put in its struct, which its caller keeps alive across the call, and `words` are
/// the arguments that operation takes.
unsafe fn serve(context: *const c_void, index: usize, words: &[u64]) -> i32 {
    let state = context.cast::<ServedState>();
    // SAFETY: the context lives across the call, as the caller promised; the count taken here keeps it alive past a
    // release the operation itself makes.
    let state = unsafe {
        Arc::increment_strong_count(state);
        Arc::from_raw(state)
    };
    let places: Vec<*mut c_void> = words
        .iter()
        .map(|word| word as *const u64 as *mut c_void)
        .collect();
    catch_unwind(AssertUnwindSafe(|| {
        let returns = state
            .contract
            .returns(index as u32)
            .unwrap_or(RETURNS_STATUS);
        if returns == RETURNS_STATUS {
            // SAFETY: each place holds one parameter's value as the caller passed it, as a SERVE record's native
            // arguments point at each.
            unsafe {
                state
                    .contract
                    .serve(&state.methods, index as u32, places.as_ptr()) as i32
            }
        } else {
            let released = words.first().copied().unwrap_or(0);
            state
                .contract
                .release(&state.methods, index as u32, released);
            0
        }
    }))
    .unwrap_or(STATUS_REFUSED)
}

macro_rules! trampolines {
    ($($name:ident ($($word:ident),*);)*) => {
        $(
            unsafe extern "C" fn $name<const INDEX: usize>(context: *const c_void $(, $word: u64)*) -> i32 {
                // SAFETY: a caller calls this through the struct [`served`] laid out, with the context it put there
                // and the arguments its operation takes.
                unsafe { serve(context, INDEX, &[$($word),*]) }
            }
        )*
    };
}

trampolines! {
    serves_none();
    serves_one(first);
    serves_two(first, second);
    serves_three(first, second, third);
    serves_four(first, second, third, fourth);
    serves_five(first, second, third, fourth, fifth);
    serves_six(first, second, third, fourth, fifth, sixth);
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
            7 => $function::<7> as *const () as usize,
            8 => $function::<8> as *const () as usize,
            9 => $function::<9> as *const () as usize,
            10 => $function::<10> as *const () as usize,
            11 => $function::<11> as *const () as usize,
            12 => $function::<12> as *const () as usize,
            13 => $function::<13> as *const () as usize,
            14 => $function::<14> as *const () as usize,
            _ => $function::<15> as *const () as usize,
        }
    };
}

/// The trampoline of the operation at `index` taking `parameters` words after its context.
fn trampoline(index: usize, parameters: usize) -> usize {
    match parameters {
        0 => by_index!(serves_none, index),
        1 => by_index!(serves_one, index),
        2 => by_index!(serves_two, index),
        3 => by_index!(serves_three, index),
        4 => by_index!(serves_four, index),
        5 => by_index!(serves_five, index),
        _ => by_index!(serves_six, index),
    }
}
