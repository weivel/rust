//! The standard's reader of a library's text, its checks of a library beside that text and its check of one
//! description, resolved by name from the standard's binary, declared by hand from `contracts.h` and `description.h`,
//! and run as the host's [`ContractsReader`].

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use super::declared::Declared;
use crate::core::binary::SharedLibrary;
use crate::core::{Answer, DescribedDefinition, LoadFailure, RefusalStatus};
use crate::host::description::calls::{self, CallFunctions};
use crate::host::description::closures::{self, ClosureFunctions};
use crate::host::{ContractsReader, LibraryContracts, LibraryDeclaration, ReadLibraryContract};

const STATUS_OK: c_int = 0;
const STATUS_OUT_OF_MEMORY: c_int = 4;

/// `weivel_standard_refusal`, declared by hand from `standard.h`.
#[repr(C)]
pub(crate) struct StandardRefusal {
    pub(crate) size: u32,
    pub(crate) code: u32,
    pub(crate) detail: *const c_char,
    pub(crate) fix: *const c_char,
    pub(crate) path: *const c_char,
    pub(crate) storage: *mut c_void,
}

/// `weivel_standard_contract`, declared by hand from `contracts.h`.
#[repr(C)]
pub(crate) struct ContractEntry {
    pub(crate) id: *const c_char,
    pub(crate) revision: u32,
    pub(crate) table: u32,
    pub(crate) answered_by: *const c_char,
    pub(crate) description: *const c_void,
}

type Check = unsafe extern "C" fn(*const c_void, *mut StandardRefusal) -> c_int;
type Read =
    unsafe extern "C" fn(*const c_char, usize, *mut *mut c_void, *mut StandardRefusal) -> c_int;
type Named = unsafe extern "C" fn(*const c_void, *const c_char) -> *const ContractEntry;
type All = unsafe extern "C" fn(*const c_void, *mut usize) -> *const ContractEntry;
type OnContracts = unsafe extern "C" fn(*mut c_void);
type CheckLibrary =
    unsafe extern "C" fn(*const c_void, *const c_void, *mut StandardRefusal) -> c_int;
type CheckTables = unsafe extern "C" fn(
    *const c_void,
    *const c_void,
    *const *const c_void,
    usize,
    *mut StandardRefusal,
) -> c_int;
type Release = unsafe extern "C" fn(*mut StandardRefusal);

struct ContractFunctions {
    check: Check,
    read: Read,
    named: Named,
    all: All,
    keep: OnContracts,
    let_go: OnContracts,
    check_library: CheckLibrary,
    check_tables: CheckTables,
    release: Release,
    _library: SharedLibrary,
}

/// The standard's functions that read a library's text and hold the library to it, bound from its shared binary: what
/// a host takes as its reader. Cloning it shares the binding.
#[derive(Clone)]
pub struct StandardContractsReader {
    functions: Arc<ContractFunctions>,
}

impl fmt::Debug for StandardContractsReader {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StandardContractsReader")
    }
}

/// The contracts of one text, read by the standard and counted by it: cloning it holds the set once more, and the last
/// one dropped frees it, so any thread may keep a set for as long as it uses what the set describes.
pub struct StandardContracts {
    functions: Arc<ContractFunctions>,
    set: *mut c_void,
}

// SAFETY: `contracts.h` lets any thread keep, look into and release a set it holds, and nothing writes to one.
unsafe impl Send for StandardContracts {}
// SAFETY: as above.
unsafe impl Sync for StandardContracts {}

fn resolve(library: &SharedLibrary, name: &'static CStr) -> Result<*mut c_void, LoadFailure> {
    library.symbol(name).ok_or(LoadFailure::MissingFunction(
        name.to_str().unwrap_or("a function of the contracts"),
    ))
}

fn text_at(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: a refusal's texts are NUL-terminated and live until its release.
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

/// Makes the standard at `path` the one a definition made from Rust is laid out by, unless one already is.
fn install_closures(path: &Path) -> Result<(), LoadFailure> {
    let library = SharedLibrary::open(path).ok_or(LoadFailure::NotALibrary)?;
    let make = resolve(&library, c"weivel_standard_closures_make")?;
    let release = resolve(&library, c"weivel_standard_closures_release")?;
    // SAFETY: `closures.h` declares these symbols as the two functions, of the binary the library keeps open.
    let functions = unsafe { ClosureFunctions::new(make, release, Arc::new(library)) };
    closures::install(functions);
    Ok(())
}

/// Makes the standard at `path` the one a described definition is called through, unless one already is.
fn install_calls(path: &Path) -> Result<(), LoadFailure> {
    let library = SharedLibrary::open(path).ok_or(LoadFailure::NotALibrary)?;
    let raw = [
        resolve(&library, c"weivel_standard_calls_make")?,
        resolve(&library, c"weivel_standard_calls_invoke")?,
        resolve(&library, c"weivel_standard_calls_release")?,
    ];
    // SAFETY: `calls.h` declares these symbols as the three functions, of the binary the library keeps open.
    let functions = unsafe { CallFunctions::new(raw, Arc::new(library)) };
    calls::install(functions);
    Ok(())
}

/// Resolves `$name` as the function type `$type` of its header.
macro_rules! function_of {
    ($library:expr, $name:literal as $type:ty) => {{
        let address = resolve($library, $name)?;
        // SAFETY: `contracts.h`, `description.h` and `standard.h` declare the symbol as a function of exactly this type.
        unsafe { std::mem::transmute::<*mut c_void, $type>(address) }
    }};
}

impl ContractFunctions {
    /// Runs one function with an empty refusal of the crate's own, answering its refusal as the caller's mistake, which
    /// says what it was `about`.
    fn run(
        &self,
        about: &str,
        call: impl FnOnce(*mut StandardRefusal) -> c_int,
    ) -> Result<(), Answer> {
        let mut refusal = StandardRefusal {
            size: size_of::<StandardRefusal>() as u32,
            code: 0,
            detail: std::ptr::null(),
            fix: std::ptr::null(),
            path: std::ptr::null(),
            storage: std::ptr::null_mut(),
        };
        let status = call(&mut refusal);
        let answer = match status {
            STATUS_OK => Ok(()),
            STATUS_OUT_OF_MEMORY => Err(Answer::Refused {
                status: RefusalStatus::OutOfMemory,
                refusal: None,
            }),
            _ => Err(Answer::Mistake(format!(
                "the standard refused {about} at `{}`: {} {}",
                text_at(refusal.path),
                text_at(refusal.detail),
                text_at(refusal.fix)
            ))),
        };
        // SAFETY: the refusal is the crate's own, released exactly once, empty or filled.
        unsafe { (self.release)(&mut refusal) };
        answer
    }
}

impl StandardContractsReader {
    /// Opens the standard's shared binary at `path` and resolves what reads and checks a text, a library and a
    /// description.
    pub fn load(path: impl AsRef<Path>) -> Result<StandardContractsReader, LoadFailure> {
        let library = SharedLibrary::open(path.as_ref()).ok_or(LoadFailure::NotALibrary)?;
        let functions = ContractFunctions {
            check: function_of!(&library, c"weivel_standard_description_check" as Check),
            read: function_of!(&library, c"weivel_standard_read_contracts" as Read),
            named: function_of!(&library, c"weivel_standard_contract_named" as Named),
            all: function_of!(&library, c"weivel_standard_contracts_all" as All),
            keep: function_of!(&library, c"weivel_standard_contracts_keep" as OnContracts),
            let_go: function_of!(
                &library,
                c"weivel_standard_contracts_release" as OnContracts
            ),
            check_library: function_of!(&library, c"weivel_standard_library_check" as CheckLibrary),
            check_tables: function_of!(
                &library,
                c"weivel_standard_library_check_tables" as CheckTables
            ),
            release: function_of!(&library, c"weivel_standard_refusal_release" as Release),
            _library: library,
        };
        install_closures(path.as_ref())?;
        install_calls(path.as_ref())?;
        Ok(StandardContractsReader {
            functions: Arc::new(functions),
        })
    }

    /// Reads a text of contracts, copying what it keeps of it; refused as [`Answer::Mistake`], naming the line.
    pub fn read_contracts(&self, text: &[u8]) -> Result<StandardContracts, Answer> {
        let mut set = std::ptr::null_mut();
        self.functions.run("the text of contracts", |refusal| {
            // SAFETY: the text is lent for the call, and the out pointer and the refusal are the crate's own.
            unsafe { (self.functions.read)(text.as_ptr().cast(), text.len(), &mut set, refusal) }
        })?;
        Ok(StandardContracts {
            functions: self.functions.clone(),
            set,
        })
    }
}

impl ContractsReader for StandardContractsReader {
    fn read(&self, text: &CStr) -> Result<Box<dyn LibraryContracts>, Answer> {
        Ok(Box::new(self.read_contracts(text.to_bytes())?))
    }

    fn check_description(&self, described: &DescribedDefinition) -> Result<(), Answer> {
        let description = described.description_address() as *const c_void;
        // SAFETY: the address was answered by a library the host holds open across the check, and the refusal is
        // the crate's own of its size.
        self.functions.run("the description", |refusal| unsafe {
            (self.functions.check)(description, refusal)
        })
    }
}

/// # Safety
/// `entry` is a contract of a set held across the call.
unsafe fn contract_at(entry: &ContractEntry) -> ReadLibraryContract {
    ReadLibraryContract {
        id: text_at(entry.id),
        revision: entry.revision,
        answered_by: (!entry.answered_by.is_null()).then(|| text_at(entry.answered_by)),
        description: entry.description as usize,
    }
}

impl StandardContracts {
    /// Every contract, in the order of the text.
    pub fn all(&self) -> Vec<ReadLibraryContract> {
        let mut count = 0;
        // SAFETY: the set is held, and the count is the crate's own.
        let first = unsafe { (self.functions.all)(self.set, &mut count) };
        // SAFETY: the standard answers `count` contracts at `first`, which live as long as the set.
        (0..count)
            .map(|at| unsafe { contract_at(&*first.add(at)) })
            .collect()
    }
}

impl Clone for StandardContracts {
    fn clone(&self) -> StandardContracts {
        // SAFETY: the set is held.
        unsafe { (self.functions.keep)(self.set) };
        StandardContracts {
            functions: self.functions.clone(),
            set: self.set,
        }
    }
}

impl Drop for StandardContracts {
    fn drop(&mut self) {
        // SAFETY: each value holds the set once and lets go of it once, here.
        unsafe { (self.functions.let_go)(self.set) };
    }
}

impl fmt::Debug for StandardContracts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.all()).finish()
    }
}

impl LibraryContracts for StandardContracts {
    fn check(&self, declaration: &LibraryDeclaration) -> Result<(), Answer> {
        let declared = Declared::of(declaration)?;
        self.functions.run(&declaration.import_name, |refusal| {
            // SAFETY: the declaration and the set are held across the call, and the refusal is the crate's own.
            unsafe { (self.functions.check_library)(declared.address(), self.set, refusal) }
        })
    }

    fn check_definitions(
        &self,
        declaration: &LibraryDeclaration,
        definitions: &[usize],
    ) -> Result<(), Answer> {
        let declared = Declared::of(declaration)?;
        let tables: Vec<*const c_void> = definitions
            .iter()
            .map(|address| *address as *const c_void)
            .collect();
        self.functions.run(&declaration.import_name, |refusal| {
            // SAFETY: as above; each address is NULL or a struct beginning with its size, answered by a library that is
            // open across the call.
            unsafe {
                (self.functions.check_tables)(
                    declared.address(),
                    self.set,
                    tables.as_ptr(),
                    tables.len(),
                    refusal,
                )
            }
        })
    }

    fn named(&self, id: &str) -> Option<ReadLibraryContract> {
        let id = CString::new(id).ok()?;
        // SAFETY: the set is held, and the id lives across the call.
        let entry = unsafe { (self.functions.named)(self.set, id.as_ptr()) };
        // SAFETY: a contract the set answers lives as long as the set.
        (!entry.is_null()).then(|| unsafe { contract_at(&*entry) })
    }
}
