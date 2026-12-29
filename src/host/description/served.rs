//! A definition made in C from [`Methods`] by the standard's closures, its context the served state, each operation's
//! arguments handed over laid out as the wire engine hands a HOST_NATIVE provider a call, to the contract's server, so
//! a method answers the definition's operations, answers and refusals included, exactly as it answers a provider's
//! served across.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use super::abi::RETURNS_STATUS;
use super::closures::MadeDefinition;
use super::definition::Binding;
use super::handed::HandedDefinition;
use super::native::NativeContract;
use crate::core::STATUS_OUTCOME_UNKNOWN;
use crate::host::Methods;

/// What a served definition's context points at.
struct ServedState {
    contract: NativeContract,
    methods: Methods,
}

/// Makes the definition `binding`'s description describes, each operation answered by the method of its name in
/// `methods`.
pub(super) fn served(binding: &Arc<Binding>, methods: Methods) -> Result<HandedDefinition, String> {
    let state = Arc::new(ServedState {
        contract: NativeContract::of_binding(binding.clone()),
        methods,
    });
    // SAFETY: the description is the binding's checked one, which the handed definition keeps alive with the state.
    let made = unsafe {
        MadeDefinition::make(
            binding.description().address,
            serve,
            Arc::as_ptr(&state).cast(),
        )
    }?;
    Ok(HandedDefinition::made(binding.clone(), state, made))
}

/// The value a release's one parameter after the context holds: the pointer it releases.
///
/// # Safety
/// `arguments` are a release's, one pointer per parameter after the context.
unsafe fn released_by(arguments: *mut *mut c_void, parameters: usize) -> u64 {
    if parameters == 0 {
        return 0;
    }
    // SAFETY: as the caller promised, the first argument points at the released pointer.
    unsafe { (*arguments).cast::<usize>().read_unaligned() as u64 }
}

/// Serves one call of the operation at `operation`: a status-answering one through the contract's server, which
/// answers its status, a release through the contract's release.
///
/// # Safety
/// `context` is the state [`served`] made the definition with, which its holder keeps alive across the call, and
/// `arguments` are the call's, as the standard's closures hand them.
unsafe extern "C" fn serve(
    context: *mut c_void,
    operation: usize,
    arguments: *mut *mut c_void,
) -> i32 {
    let state = context.cast_const().cast::<ServedState>();
    // SAFETY: the context lives across the call, as the caller promised; the count taken here keeps it alive past a
    // release the operation itself makes.
    let state = unsafe {
        Arc::increment_strong_count(state);
        Arc::from_raw(state)
    };
    catch_unwind(AssertUnwindSafe(|| {
        let index = operation as u32;
        if state.contract.returns(index).unwrap_or(RETURNS_STATUS) == RETURNS_STATUS {
            // SAFETY: the arguments are one pointer per parameter at its value, as a SERVE record's native arguments.
            unsafe {
                state
                    .contract
                    .serve(&state.methods, index, arguments.cast_const())
                    .status
            }
        } else {
            let parameters = state.contract.parameters_after_context(index);
            // SAFETY: as the caller promised.
            let released = unsafe { released_by(arguments, parameters) };
            state.contract.release(&state.methods, index, released);
            0
        }
    }))
    .unwrap_or(STATUS_OUTCOME_UNKNOWN)
}
