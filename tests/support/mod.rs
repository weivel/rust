//! What every test target shares: the native files `scripts/native` gathers, the kit's layer vectors, and a listener
//! and a sink that record.

#![allow(dead_code)]

pub mod loaded;

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX, EXE_SUFFIX};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use weivel_rust::core::{
    Core, CoreBinary, CoreOptions, ErrorSink, Event, EventPayload, Failure, Listener, Wrapping,
};

/// The repository's root, where `siblings/` and `build/` lie.
pub fn repository_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// A file `scripts/native` gathered into `build/native`.
pub fn native_file(name: &str) -> PathBuf {
    let path = repository_root().join("build").join("native").join(name);
    assert!(
        path.is_file(),
        "{} is missing: run `cargo run -p native` first, which builds it",
        path.display()
    );
    path
}

/// The shared library CMake builds under `name`.
pub fn shared_library(name: &str) -> PathBuf {
    native_file(&format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"))
}

/// The kit's `stub-host`, which `scripts/native` gathers with its declarations beside it.
pub fn stub_host_library() -> PathBuf {
    native_file(&format!("stub-host/{DLL_PREFIX}stub-host{DLL_SUFFIX}"))
}

/// A program `scripts/native` gathered as `name`.
pub fn program(name: &str) -> PathBuf {
    native_file(&format!("{name}{EXE_SUFFIX}"))
}

/// The pinned standard's JSON reader, bound from its shared library.
pub fn standard_json() -> weivel_rust::standard::StandardJson {
    weivel_rust::standard::StandardJson::load(shared_library("weivel_standard"))
        .expect("the pinned standard loads")
}

/// The pinned standard's reader of the text a library carries, bound from its shared library.
pub fn standard_contracts_reader() -> weivel_rust::standard::StandardContractsReader {
    weivel_rust::standard::StandardContractsReader::load(shared_library("weivel_standard"))
        .expect("the pinned standard's reader loads")
}

/// The declaration `file` of the pinned standard's test library `library`, as the standard reads it.
pub fn standards_declaration(library: &str, file: &str) -> weivel_rust::host::LibraryDeclaration {
    let path = repository_root()
        .join("siblings/standard/test")
        .join(library)
        .join(file);
    let json =
        std::fs::read(&path).unwrap_or_else(|error| panic!("{} reads: {error}", path.display()));
    weivel_rust::standard::Standard::load(shared_library("weivel_standard"))
        .expect("the pinned standard loads")
        .read_library(&json)
        .expect("the declaration is one the standard takes")
}

/// The declaration of the standard's described library: its mirror, its walker and the contract it publishes.
pub fn described_declaration() -> weivel_rust::host::LibraryDeclaration {
    standards_declaration("described", "library.json")
}

/// The pinned kit's layer vectors, under `siblings/conformance`.
pub fn layer_vector_directory() -> PathBuf {
    let directory = repository_root()
        .join("siblings")
        .join("conformance")
        .join("vectors")
        .join("layer");
    assert!(
        directory.is_dir(),
        "{} is missing: link or clone the conformance kit at the commit repo.json pins",
        directory.display()
    );
    directory
}

/// The pinned core's binary, loaded.
pub fn core_binary() -> CoreBinary {
    CoreBinary::load(shared_library("weivel_core")).expect("the pinned core loads")
}

/// Every event a listener heard, in the order it heard them.
#[derive(Clone, Default)]
pub struct Heard {
    pub events: Arc<Mutex<Vec<Event>>>,
}

impl Heard {
    pub fn listener(&self) -> Listener {
        let events = self.events.clone();
        Arc::new(move |_core: &Core, event: &Event| events.lock().unwrap().push(event.clone()))
    }

    pub fn all(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    pub fn payloads(&self) -> Vec<EventPayload> {
        self.all().into_iter().map(|event| event.payload).collect()
    }

    pub fn clear(&self) {
        self.events.lock().unwrap().clear();
    }
}

/// Every failure a sink was told.
#[derive(Default)]
pub struct Told {
    pub failures: Mutex<Vec<Failure>>,
}

impl ErrorSink for Told {
    fn report(&self, failure: &Failure) {
        self.failures.lock().unwrap().push(failure.clone());
    }
}

impl Told {
    pub fn all(&self) -> Vec<Failure> {
        self.failures.lock().unwrap().clone()
    }
}

/// A core of the pinned binary with a recording listener and sink.
pub fn recorded_core(options: &CoreOptions) -> (Core, Heard, Arc<Told>) {
    let heard = Heard::default();
    let told = Arc::new(Told::default());
    let wrapping = Wrapping {
        listener: Some(heard.listener()),
        sink: Some(told.clone()),
    };
    let core = Core::create(&core_binary(), options, wrapping).expect("the core is created");
    (core, heard, told)
}

/// The function `symbol` of the pinned standard's shared library, which stays loaded for the process.
pub fn standard_function(symbol: &std::ffi::CStr) -> *mut std::ffi::c_void {
    let function = loader::symbol(&shared_library("weivel_standard"), symbol);
    assert!(!function.is_null(), "the standard exports {symbol:?}");
    function
}

/// The description the function `symbol` of the shared library at `library` answers, the library loaded and kept
/// loaded for the process; none when it exports no such symbol.
pub fn description_of(library: &Path, symbol: &str) -> Option<*const std::ffi::c_void> {
    let name = std::ffi::CString::new(symbol).expect("the name holds no NUL");
    let function = loader::symbol(library, &name);
    if function.is_null() {
        return None;
    }
    // SAFETY: the symbol is the standard's describe output, a function answering its description.
    let describe: unsafe extern "C" fn() -> *const std::ffi::c_void =
        unsafe { std::mem::transmute(function) };
    // SAFETY: as above.
    Some(unsafe { describe() })
}

#[cfg(windows)]
mod loader {
    use std::ffi::{CStr, c_char, c_void};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    pub fn symbol(path: &std::path::Path, name: &CStr) -> *mut c_void {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a NUL-terminated wide path and a NUL-terminated name; the library stays loaded for the process.
        unsafe {
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                return module;
            }
            GetProcAddress(module, name.as_ptr())
        }
    }
}

#[cfg(unix)]
mod loader {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};

    const LOAD_NOW: c_int = 2;

    unsafe extern "C" {
        fn dlopen(file_name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    pub fn symbol(path: &std::path::Path, name: &CStr) -> *mut c_void {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return std::ptr::null_mut();
        };
        // SAFETY: NUL-terminated texts; the library stays loaded for the process.
        unsafe {
            let module = dlopen(path.as_ptr(), LOAD_NOW);
            if module.is_null() {
                return module;
            }
            dlsym(module, name.as_ptr())
        }
    }
}
