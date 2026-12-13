//! A C definition the standard makes from its description (`weivel/closures.h`): every operation a libffi closure that
//! hands its call to one callback, laid out as the wire engine hands a HOST_NATIVE provider a SERVE, so no count of
//! operations, parameters or floating-point arguments limits what Rust serves beyond libffi's own.

use std::any::Any;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

/// What every closure of a made definition calls: the context make was handed, the operation's index in the
/// description's `operations`, and one pointer per parameter after the context.
pub(crate) type ClosureCall = unsafe extern "C" fn(*mut c_void, usize, *mut *mut c_void) -> i32;

type Make = unsafe extern "C" fn(
    *const c_void,
    ClosureCall,
    *mut c_void,
    *mut c_void,
    *mut *mut c_void,
    *mut *const c_void,
) -> i32;
type Release = unsafe extern "C" fn(*mut c_void);

const STATUS_OK: i32 = 0;
const STATUS_REFUSED: i32 = 3;

/// `weivel_standard_closures_make` and `weivel_standard_closures_release`, bound from the standard's binary, which
/// `binary` keeps open.
pub(crate) struct ClosureFunctions {
    make: Make,
    release: Release,
    raw: (*mut c_void, *mut c_void),
    _binary: Arc<dyn Any + Send + Sync>,
}

impl ClosureFunctions {
    /// The two functions at `make` and `release`.
    ///
    /// # Safety
    /// `make` and `release` are `weivel_standard_closures_make` and `weivel_standard_closures_release` of the binary
    /// `binary` keeps open.
    pub(crate) unsafe fn new(
        make: *mut c_void,
        release: *mut c_void,
        binary: Arc<dyn Any + Send + Sync>,
    ) -> ClosureFunctions {
        // SAFETY: as the caller promised.
        unsafe {
            ClosureFunctions {
                make: std::mem::transmute::<*mut c_void, Make>(make),
                release: std::mem::transmute::<*mut c_void, Release>(release),
                raw: (make, release),
                _binary: binary,
            }
        }
    }
}

/// The standard whose closures a definition made from methods is laid out by: the first one the process loaded the
/// descriptions of.
///
/// @implNote Process-wide because a definition is made deep inside a value's writing, where no host is at hand, and the
/// standard is one binary per process in every program weivel ships; a second standard loaded later makes nothing.
// SAFETY: the two pointers are functions of a binary kept open, callable from any thread.
unsafe impl Send for ClosureFunctions {}
// SAFETY: as above.
unsafe impl Sync for ClosureFunctions {}

static INSTALLED: OnceLock<Arc<ClosureFunctions>> = OnceLock::new();

/// Makes `functions` the standard closures are made by, unless one already is.
pub(crate) fn install(functions: ClosureFunctions) {
    let _ = INSTALLED.set(Arc::new(functions));
}

/// The two functions installed, untyped, for the plugin seam to hand a plugin's copy of the crate.
pub(crate) fn installed() -> Option<(*mut c_void, *mut c_void)> {
    INSTALLED.get().map(|functions| functions.raw)
}

/// A definition the standard made, its struct and closures freed when it drops, which its holders end their use of
/// first.
pub(crate) struct MadeDefinition {
    made: *mut c_void,
    definition: usize,
    functions: Arc<ClosureFunctions>,
}

// SAFETY: a made definition may be called from any thread while held (`closures.h`), and it is released once, on drop.
unsafe impl Send for MadeDefinition {}
// SAFETY: as above.
unsafe impl Sync for MadeDefinition {}

impl MadeDefinition {
    /// Makes the definition `description` lays out, each operation calling `call` with `context`.
    ///
    /// # Safety
    /// `description` is a checked description that outlives the made definition, and `context` is valid for every call
    /// `call` is handed while the definition is held.
    pub(crate) unsafe fn make(
        description: usize,
        call: ClosureCall,
        context: *const c_void,
    ) -> Result<MadeDefinition, String> {
        let functions = INSTALLED.get().cloned().ok_or_else(|| {
            "no standard was loaded, and a definition made from Rust is laid out by the standard's closures".to_owned()
        })?;
        let mut made = std::ptr::null_mut();
        let mut definition = std::ptr::null();
        // SAFETY: as the caller promised; no refusal is asked for.
        let status = unsafe {
            (functions.make)(
                description as *const c_void,
                call,
                context.cast_mut(),
                std::ptr::null_mut(),
                &mut made,
                &mut definition,
            )
        };
        match status {
            STATUS_OK => Ok(MadeDefinition {
                made,
                definition: definition as usize,
                functions,
            }),
            STATUS_REFUSED => Err(
                "the system forbids this process the executable memory a definition made from Rust needs"
                    .to_owned(),
            ),
            status => Err(format!(
                "the standard could not make the definition: status {status}"
            )),
        }
    }

    /// The address of its struct.
    pub(crate) fn address(&self) -> usize {
        self.definition
    }
}

impl Drop for MadeDefinition {
    fn drop(&mut self) {
        // SAFETY: made once, released once; its holders ended every call into it before dropping it.
        unsafe { (self.functions.release)(self.made) };
    }
}
