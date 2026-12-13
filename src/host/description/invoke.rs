//! The call of a release, whose one shape Rust types at the call, and the value one parameter is written as; an
//! operation is called through the standard's calls (`calls.rs`).

/// The value of one scalar parameter or member: every integer and pointer as a 64-bit word, a `double` as itself.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Slot {
    Word(u64),
    Float(f64),
}

/// Calls the release at `function` with its context and the one thing it frees.
///
/// # Safety
/// `function` is a release of a definition whose binary stays mapped across the call, `void f(void *, T *)`, and
/// `pointer` is what it frees, handed to it once.
pub(crate) unsafe fn call_release(function: usize, context: usize, pointer: usize) {
    // SAFETY: as the caller promised.
    let typed = unsafe {
        std::mem::transmute::<
            usize,
            unsafe extern "C" fn(*mut std::ffi::c_void, *mut std::ffi::c_void),
        >(function)
    };
    // SAFETY: as the caller promised.
    unsafe { typed(context as *mut _, pointer as *mut _) }
}

/// A release of one definition's struct, with that definition's context, or nothing where the provider left it NULL
/// or its struct ends before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReleaseCall {
    function: usize,
    context: usize,
}

impl ReleaseCall {
    /// The release at `function`, 0 for none, read from a definition's struct at the bind; only a definition's own
    /// release with its own context is ever made into one.
    pub(crate) fn new(function: usize, context: usize) -> ReleaseCall {
        ReleaseCall { function, context }
    }

    /// Frees `pointer`, which its caller hands over once while the binary stays mapped; a release the provider does
    /// not offer frees nothing.
    pub(crate) fn free(&self, pointer: usize) {
        if self.function == 0 {
            return;
        }
        // SAFETY: the function is the definition's release, read from its struct while its binary was mapped, and
        // its caller holds the binary mapped across the call and hands each answer, refusal or handle over once.
        unsafe { call_release(self.function, self.context, pointer) }
    }
}
