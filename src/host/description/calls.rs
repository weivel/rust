//! An operation of a C definition called through the standard (`weivel/calls.h`): a description's calls prepared once
//! through libffi, then any operation of a definition it lays out called with one pointer per parameter after the
//! context, so no count of parameters or floating-point arguments limits what Rust calls beyond libffi's own.

use std::any::Any;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use super::holdings::Mapping;

type Make = unsafe extern "C" fn(*const c_void, *mut c_void, *mut *mut c_void) -> i32;
type Invoke =
    unsafe extern "C" fn(*const c_void, *const c_void, usize, *mut *mut c_void, *mut i32) -> i32;
type Release = unsafe extern "C" fn(*mut c_void);

const STATUS_OK: i32 = 0;
const STATUS_REFUSED: i32 = 3;

/// `weivel_standard_calls_make`, `weivel_standard_calls_invoke` and `weivel_standard_calls_release`, bound from the
/// standard's binary, which `binary` keeps open.
pub(crate) struct CallFunctions {
    make: Make,
    invoke: Invoke,
    release: Release,
    raw: [*mut c_void; 3],
    _binary: Arc<dyn Any + Send + Sync>,
}

impl CallFunctions {
    /// The three functions at `raw`: make, invoke and release, in that order.
    ///
    /// # Safety
    /// `raw` holds `weivel_standard_calls_make`, `weivel_standard_calls_invoke` and `weivel_standard_calls_release` of
    /// the binary `binary` keeps open.
    pub(crate) unsafe fn new(
        raw: [*mut c_void; 3],
        binary: Arc<dyn Any + Send + Sync>,
    ) -> CallFunctions {
        // SAFETY: as the caller promised.
        unsafe {
            CallFunctions {
                make: std::mem::transmute::<*mut c_void, Make>(raw[0]),
                invoke: std::mem::transmute::<*mut c_void, Invoke>(raw[1]),
                release: std::mem::transmute::<*mut c_void, Release>(raw[2]),
                raw,
                _binary: binary,
            }
        }
    }
}

/// The standard a described definition is called through: the first one the process loaded the descriptions of.
///
/// @implNote Process-wide for the reason the closures are (`closures.rs`): a definition is bound deep inside a value's
/// reading, where no host is at hand, and the standard is one binary per process in every program weivel ships.
// SAFETY: the three pointers are functions of a binary kept open, callable from any thread.
unsafe impl Send for CallFunctions {}
// SAFETY: as above.
unsafe impl Sync for CallFunctions {}

static INSTALLED: OnceLock<Arc<CallFunctions>> = OnceLock::new();

/// Makes `functions` the standard's calls described definitions are called through, unless one already is.
pub(crate) fn install(functions: CallFunctions) {
    let _ = INSTALLED.set(Arc::new(functions));
}

/// The three functions installed, untyped, for the plugin seam to hand a plugin's copy of the crate.
pub(crate) fn installed() -> Option<[*mut c_void; 3]> {
    INSTALLED.get().map(|functions| functions.raw)
}

/// The calls of one description, prepared through the standard at the first call.
pub(crate) struct DescriptionCalls {
    description: usize,
    mapping: Mapping,
    prepared: OnceLock<Result<PreparedCalls, String>>,
}

impl DescriptionCalls {
    /// The calls of the checked description at `description`, which lies in the binary `mapping` holds, prepared at
    /// the first call.
    pub(crate) fn new(description: usize, mapping: Mapping) -> DescriptionCalls {
        DescriptionCalls {
            description,
            mapping,
            prepared: OnceLock::new(),
        }
    }

    /// The prepared calls, prepared now if no call has yet, or why they cannot be.
    pub(crate) fn prepared(&self) -> Result<&PreparedCalls, &str> {
        if let Some(prepared) = self.prepared.get() {
            return prepared.as_ref().map_err(String::as_str);
        }
        let Some(_mapped) = self.mapping.hold() else {
            return Err("the binary its description lies in has closed");
        };
        self.prepared
            // SAFETY: the description was checked before it was bound, and its binary is held mapped across this.
            .get_or_init(|| unsafe { PreparedCalls::make(self.description, self.mapping.clone()) })
            .as_ref()
            .map_err(String::as_str)
    }
}

/// One description's calls the standard prepared, freed when it drops, after every call through it has returned.
///
/// @implNote `weivel_standard_calls_release` reads the description, so the calls are freed only while the binary the
/// description lies in is still mapped; calls outliving their binary's close, as a bound definition its holder keeps
/// past the unload does, stay allocated, since nothing can free them safely then.
pub(crate) struct PreparedCalls {
    prepared: *mut c_void,
    functions: Arc<CallFunctions>,
    mapping: Mapping,
}

// SAFETY: prepared calls may be invoked from any thread, concurrently, while held (`calls.h`), and are released once,
// on drop, when no invoke can still run.
unsafe impl Send for PreparedCalls {}
// SAFETY: as above.
unsafe impl Sync for PreparedCalls {}

impl PreparedCalls {
    /// Prepares the call of every operation of the description at `description`, which lies in the binary `mapping`
    /// holds.
    ///
    /// # Safety
    /// `description` is a checked description, mapped across this call.
    unsafe fn make(description: usize, mapping: Mapping) -> Result<PreparedCalls, String> {
        let functions = INSTALLED.get().cloned().ok_or_else(|| {
            "no standard was loaded, and a described definition is called through the standard's calls".to_owned()
        })?;
        let mut prepared = std::ptr::null_mut();
        // SAFETY: as the caller promised; no refusal is asked for.
        let status = unsafe {
            (functions.make)(
                description as *const c_void,
                std::ptr::null_mut(),
                &mut prepared,
            )
        };
        match status {
            STATUS_OK => Ok(PreparedCalls {
                prepared,
                functions,
                mapping,
            }),
            STATUS_REFUSED => Err(
                "libffi cannot prepare the call of one of its operations on this platform"
                    .to_owned(),
            ),
            status => Err(format!(
                "the standard could not prepare its calls: status {status}"
            )),
        }
    }

    /// Calls operation `operation`, its index among the description's operations, of the definition at `definition`,
    /// answering the status it returned, or the standard's own status when it made no call.
    ///
    /// # Safety
    /// `definition` is laid out by the description these calls were prepared from, its binary mapped across the call,
    /// and `arguments` holds one pointer per parameter after the context, each at a value of that parameter's kind,
    /// every pointer among those values valid for what the operation does with it.
    pub(crate) unsafe fn invoke(
        &self,
        definition: usize,
        operation: usize,
        arguments: &mut [*mut c_void],
    ) -> Result<i32, i32> {
        let mut answered = STATUS_OK;
        // SAFETY: as the caller promised; the prepared calls are held across the call.
        let status = unsafe {
            (self.functions.invoke)(
                self.prepared,
                definition as *const c_void,
                operation,
                arguments.as_mut_ptr(),
                &mut answered,
            )
        };
        match status {
            STATUS_OK => Ok(answered),
            status => Err(status),
        }
    }
}

impl Drop for PreparedCalls {
    fn drop(&mut self) {
        let Some(_mapped) = self.mapping.hold() else {
            return;
        };
        // SAFETY: prepared once, released once, by its one holder, which ends every call through it first; the
        // description it reads is mapped across the release.
        unsafe { (self.functions.release)(self.prepared) };
    }
}
