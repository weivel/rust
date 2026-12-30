//! The standard's wire driver and engine, resolved by name from the standard's binary and declared by hand from
//! `wire_driver.h` and `wire_engine.h`: the driver runs every thread, reads and writes every connection and calls the
//! engine, which owns every byte that crosses, so the crate writes no wire code of its own.

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::sync::Arc;

use super::contracts::StandardRefusal;
use crate::core::LoadFailure;
use crate::core::binary::SharedLibrary;

/// `WEIVEL_STANDARD_WIRE_ENGINE_VERSION` this binding is built against.
pub(crate) const ENGINE_VERSION: u32 = 15;
pub(crate) const ENGINE_DONE: u32 = 0;
pub(crate) const ENGINE_ENDED: u32 = 3;
pub(crate) const SERVED_BY_HOST_NATIVE: u32 = 3;
pub(crate) const MIRROR_ACTIVE: u32 = 1;
pub(crate) const MIRROR_REFUSED: u32 = 2;
pub(crate) const WHY_HOST: u32 = 1;
pub(crate) const WHY_HANDSHAKE: u32 = 2;
pub(crate) const WHY_CLOSED: u32 = 7;
pub(crate) const WHY_VERSION: u32 = 8;
pub(crate) const LEVEL_INFO: u32 = 1;

/// `weivel_standard_wire_driver_capability`.
#[repr(C)]
pub(crate) struct DriverCapability {
    pub(crate) entry: u64,
    pub(crate) capability: *const c_char,
}

type MirrorCallback = unsafe extern "C" fn(
    *mut c_void,
    u64,
    u64,
    *const c_char,
    *const c_char,
    usize,
    *const DriverCapability,
);
type ServeCallback =
    unsafe extern "C" fn(*mut c_void, u64, u64, u32, u32, u32, *mut c_void, *const u8, usize);
type ReleaseCallback = unsafe extern "C" fn(*mut c_void, u64, u64, u32, u32, u64);

/// `weivel_standard_wire_driver_callbacks`.
#[repr(C)]
pub(crate) struct DriverCallbacks {
    pub(crate) size: u32,
    pub(crate) context: *mut c_void,
    pub(crate) mirror: Option<MirrorCallback>,
    pub(crate) withdrawn: Option<unsafe extern "C" fn(*mut c_void, u64)>,
    pub(crate) provider_idle: Option<unsafe extern "C" fn(*mut c_void, u64)>,
    pub(crate) ended: Option<unsafe extern "C" fn(*mut c_void, u64, u64, u32, *const c_char)>,
    pub(crate) log: Option<unsafe extern "C" fn(*mut c_void, u32, *const c_char)>,
    pub(crate) listed: Option<unsafe extern "C" fn(*mut c_void, u64, u32)>,
    pub(crate) connected: Option<unsafe extern "C" fn(*mut c_void, u64, u64)>,
    pub(crate) serve: Option<ServeCallback>,
    pub(crate) release: Option<ReleaseCallback>,
    pub(crate) let_go: Option<unsafe extern "C" fn(*mut c_void, u64, u64, u64)>,
    pub(crate) cancels_ran: Option<unsafe extern "C" fn(*mut c_void, u64)>,
}

/// `weivel_standard_wire_driver_options`.
#[repr(C)]
pub(crate) struct DriverOptions {
    pub(crate) size: u32,
    pub(crate) callbacks: *const DriverCallbacks,
    pub(crate) limits: *const c_void,
    pub(crate) bounds: *const c_void,
    pub(crate) withdrawal_milliseconds: u32,
    pub(crate) thread_ceiling: u32,
}

/// `weivel_standard_host_export`.
#[repr(C)]
pub(crate) struct HostExport {
    pub(crate) capabilities: *const *const c_char,
    pub(crate) capability_count: usize,
    pub(crate) endpoint: *const c_char,
    pub(crate) secret: *const u8,
    pub(crate) secret_length: usize,
}

/// `weivel_standard_wire_engine_provider`.
#[repr(C)]
pub(crate) struct EngineProvider {
    pub(crate) size: u32,
    pub(crate) capability: *const c_char,
    pub(crate) import_name: *const c_char,
    pub(crate) identity: *const c_char,
    pub(crate) serving: u32,
    pub(crate) definition: *const c_void,
    pub(crate) token: u64,
    pub(crate) capabilities: *const *const c_char,
    pub(crate) definitions: *const *const c_void,
    pub(crate) capability_count: usize,
}

/// An engine, opaque.
pub(crate) type Engine = c_void;
/// A function of the engine's table this binding never calls.
type Unused = *const c_void;

/// `weivel_standard_wire_engine_functions`, its every function in order.
#[repr(C)]
pub(crate) struct EngineFunctions {
    pub(crate) size: u32,
    pub(crate) version: u32,
    pub(crate) create: Unused,
    pub(crate) destroy: Unused,
    pub(crate) advance: Unused,
    pub(crate) next_deadline: Unused,
    pub(crate) mark_thread: Unused,
    pub(crate) records: Unused,
    pub(crate) contract: unsafe extern "C" fn(
        *mut Engine,
        *const c_char,
        *const c_void,
        *mut StandardRefusal,
    ) -> u32,
    pub(crate) export_capabilities:
        unsafe extern "C" fn(*mut Engine, *const HostExport, *mut u64) -> u32,
    pub(crate) provide:
        unsafe extern "C" fn(*mut Engine, u64, *const EngineProvider, *mut u64) -> u32,
    pub(crate) withdraw: unsafe extern "C" fn(*mut Engine, u64) -> u32,
    pub(crate) open: Unused,
    pub(crate) feed: Unused,
    pub(crate) take: Unused,
    pub(crate) writable: Unused,
    pub(crate) end: Unused,
    pub(crate) adopt: Unused,
    pub(crate) call: Unused,
    pub(crate) invoke: Unused,
    pub(crate) answer: unsafe extern "C" fn(*mut Engine, *mut c_void, u64, u32) -> u32,
    pub(crate) release: Unused,
    pub(crate) description: Unused,
    pub(crate) stand_in: unsafe extern "C" fn(*mut Engine, u64, *mut *const c_void) -> u32,
    pub(crate) is_stand_in: Unused,
    pub(crate) run: Unused,
    pub(crate) mirrored: unsafe extern "C" fn(*mut Engine, u64, u32) -> u32,
    pub(crate) forget: unsafe extern "C" fn(*mut Engine, u64) -> u32,
    pub(crate) enter_serve: Unused,
    pub(crate) leave_serve: Unused,
}

/// A driver, opaque.
pub(crate) type Driver = c_void;

type DriverCreate = unsafe extern "C" fn(*const DriverOptions, *mut *mut Driver) -> u32;
type DriverEngine = unsafe extern "C" fn(*mut Driver) -> *mut Engine;
type DriverApi = unsafe extern "C" fn() -> *const EngineFunctions;
type DriverListen = unsafe extern "C" fn(
    *mut Driver,
    u64,
    *const c_char,
    *const u8,
    usize,
    *mut StandardRefusal,
) -> u32;
type DriverConnect = unsafe extern "C" fn(
    *mut Driver,
    *const c_char,
    *const u8,
    usize,
    *mut u64,
    *mut StandardRefusal,
) -> u32;
type DriverStopConnecting = unsafe extern "C" fn(*mut Driver);
type DriverEnd = unsafe extern "C" fn(*mut Driver, u64) -> u32;
type DriverAccepted = unsafe extern "C" fn(*mut Driver, u64, *mut u64, usize, *mut usize) -> u32;
type DriverDestroy = unsafe extern "C" fn(*mut Driver);
type RefusalRelease = unsafe extern "C" fn(*mut StandardRefusal);

/// The driver's functions, from the standard's binary, which they keep open.
pub(crate) struct WireFunctions {
    pub(crate) create: DriverCreate,
    pub(crate) engine: DriverEngine,
    pub(crate) api: DriverApi,
    pub(crate) listen: DriverListen,
    pub(crate) connect: DriverConnect,
    pub(crate) stop_connecting: DriverStopConnecting,
    pub(crate) end: DriverEnd,
    pub(crate) accepted: DriverAccepted,
    pub(crate) destroy: DriverDestroy,
    pub(crate) refusal_release: RefusalRelease,
    _library: SharedLibrary,
}

/// The standard's wire driver, bound from its shared binary. Cloning it shares the binding.
#[derive(Clone)]
pub struct StandardWire {
    pub(crate) functions: Arc<WireFunctions>,
}

fn resolve(library: &SharedLibrary, name: &'static CStr) -> Result<*mut c_void, LoadFailure> {
    library.symbol(name).ok_or(LoadFailure::MissingFunction(
        name.to_str().unwrap_or("a standard function"),
    ))
}

impl StandardWire {
    /// Opens the standard's shared binary at `path` and binds the driver's functions.
    pub fn load(path: impl AsRef<Path>) -> Result<StandardWire, LoadFailure> {
        let library = SharedLibrary::open(path.as_ref()).ok_or(LoadFailure::NotALibrary)?;
        let create = resolve(&library, c"weivel_standard_wire_driver_create")?;
        let engine = resolve(&library, c"weivel_standard_wire_driver_engine")?;
        let api = resolve(&library, c"weivel_standard_wire_driver_api")?;
        let listen = resolve(&library, c"weivel_standard_wire_driver_listen")?;
        let connect = resolve(&library, c"weivel_standard_wire_driver_connect")?;
        let stop_connecting = resolve(&library, c"weivel_standard_wire_driver_stop_connecting")?;
        let end = resolve(&library, c"weivel_standard_wire_driver_end")?;
        let accepted = resolve(&library, c"weivel_standard_wire_driver_accepted")?;
        let destroy = resolve(&library, c"weivel_standard_wire_driver_destroy")?;
        let refusal_release = resolve(&library, c"weivel_standard_refusal_release")?;
        // SAFETY: `wire_driver.h` and `standard.h` declare these symbols as functions of exactly these types.
        let functions = unsafe {
            WireFunctions {
                create: std::mem::transmute::<*mut c_void, DriverCreate>(create),
                engine: std::mem::transmute::<*mut c_void, DriverEngine>(engine),
                api: std::mem::transmute::<*mut c_void, DriverApi>(api),
                listen: std::mem::transmute::<*mut c_void, DriverListen>(listen),
                connect: std::mem::transmute::<*mut c_void, DriverConnect>(connect),
                stop_connecting: std::mem::transmute::<*mut c_void, DriverStopConnecting>(
                    stop_connecting,
                ),
                end: std::mem::transmute::<*mut c_void, DriverEnd>(end),
                accepted: std::mem::transmute::<*mut c_void, DriverAccepted>(accepted),
                destroy: std::mem::transmute::<*mut c_void, DriverDestroy>(destroy),
                refusal_release: std::mem::transmute::<*mut c_void, RefusalRelease>(
                    refusal_release,
                ),
                _library: library,
            }
        };
        Ok(StandardWire {
            functions: Arc::new(functions),
        })
    }
}

/// An empty `weivel_standard_refusal`.
pub(crate) fn empty_refusal() -> StandardRefusal {
    StandardRefusal {
        size: size_of::<StandardRefusal>() as u32,
        code: 0,
        detail: std::ptr::null(),
        fix: std::ptr::null(),
        path: std::ptr::null(),
        storage: std::ptr::null_mut(),
    }
}
