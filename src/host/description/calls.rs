//! An operation of a C definition called through the standard (`weivel/calls.h`): a description's calls prepared once
//! through libffi, then any operation of a definition it lays out called with one pointer per parameter after the
//! context, so no count of parameters or floating-point arguments limits what Rust calls beyond libffi's own.

use std::any::Any;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::holdings::{Held, Holdings, Mapping};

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

/// The calls of one description, prepared through the standard at the first call and released at the unload of the
/// binary the description lies in, through the holdings that unload releases while the binary is still mapped. A call
/// made after that unload, while something still holds the binary mapped, prepares them again, and they are released
/// once it returns.
pub(crate) struct DescriptionCalls {
    description: usize,
    mapping: Mapping,
    holdings: Arc<Holdings>,
    current: Mutex<Option<Arc<HeldCalls>>>,
}

impl DescriptionCalls {
    /// The calls of the checked description at `description`, which lies in the binary `mapping` holds, released with
    /// `holdings`.
    pub(crate) fn new(
        description: usize,
        mapping: Mapping,
        holdings: Arc<Holdings>,
    ) -> DescriptionCalls {
        DescriptionCalls {
            description,
            mapping,
            holdings,
            current: Mutex::new(None),
        }
    }

    /// Runs `call` with the prepared calls, preparing them when none are held; why not when they cannot be prepared.
    pub(crate) fn with_prepared<T>(
        &self,
        call: impl FnOnce(&PreparedCalls) -> T,
    ) -> Result<T, String> {
        let held = self.held_for_a_call()?;
        Ok(held.use_once(call))
    }

    /// The calls held now, counted as used by one more call, prepared first when none are held or the unload released
    /// the last ones.
    fn held_for_a_call(&self) -> Result<Arc<HeldCalls>, String> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(held) = current.as_ref().filter(|held| held.take_a_use()) {
            return Ok(held.clone());
        }
        let Some(_mapped) = self.mapping.hold() else {
            return Err("the binary its description lies in has closed".to_owned());
        };
        // SAFETY: the description was checked before it was bound, and its binary is held mapped across this.
        let prepared = unsafe { PreparedCalls::make(self.description, self.mapping.clone()) }?;
        let held = Arc::new(HeldCalls {
            state: Mutex::new(HeldState {
                prepared: Some(prepared),
                users: 1,
                released: false,
            }),
        });
        let releasable: Arc<dyn Held> = held.clone();
        self.holdings.hold(&releasable);
        *current = Some(held.clone());
        Ok(held)
    }

    /// Whether calls were prepared and the binary's unload has released them since.
    #[cfg(test)]
    pub(crate) fn released(&self) -> bool {
        self.current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(|held| locked(&held.state).released)
    }
}

/// Prepared calls among a binary's holdings: released at its unload, or by the last call through them still running
/// then.
struct HeldCalls {
    state: Mutex<HeldState>,
}

struct HeldState {
    prepared: Option<PreparedCalls>,
    users: usize,
    released: bool,
}

fn locked(state: &Mutex<HeldState>) -> MutexGuard<'_, HeldState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl HeldCalls {
    /// Counts one more call using the calls, answering false once the unload released them.
    fn take_a_use(&self) -> bool {
        let mut state = locked(&self.state);
        if state.released {
            return false;
        }
        state.users += 1;
        true
    }

    /// Runs `call` with the calls a use was taken of, then ends that use, freeing the calls when the unload released
    /// them and no other call uses them.
    fn use_once<T>(&self, call: impl FnOnce(&PreparedCalls) -> T) -> T {
        let prepared: *const PreparedCalls = locked(&self.state)
            .prepared
            .as_ref()
            .expect("calls in use are still held");
        // SAFETY: the prepared calls are taken out only once no use of them is left, and this call holds one.
        let answered = call(unsafe { &*prepared });
        let freeing = {
            let mut state = locked(&self.state);
            state.users -= 1;
            if state.released && state.users == 0 {
                state.prepared.take()
            } else {
                None
            }
        };
        drop(freeing);
        answered
    }
}

impl Held for HeldCalls {
    fn release(&self) {
        let freeing = {
            let mut state = locked(&self.state);
            state.released = true;
            if state.users == 0 {
                state.prepared.take()
            } else {
                None
            }
        };
        drop(freeing);
    }
}

/// One description's calls the standard prepared, freed when it drops, after every call through it has returned.
///
/// @implNote `weivel_standard_calls_release` reads the description, so the calls are dropped at their binary's unload
/// while it is still mapped (`HeldCalls`), and the release is skipped only where no hold of the binary can be had,
/// which no unload reaches.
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
