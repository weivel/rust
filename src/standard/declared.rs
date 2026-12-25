//! A library's declaration laid out as the standard's `library.h` declares it, for the standard's functions that take
//! one.

use std::ffi::{CString, c_char, c_void};

use crate::core::Answer;
use crate::host::LibraryDeclaration;

/// `WEIVEL_STANDARD_FUNCTION_BYTES`, the kind of every function a declaration lists.
const FUNCTION_BYTES: u32 = 2;

/// `weivel_standard_library_function`, declared by hand from `library.h`.
#[repr(C)]
pub(crate) struct DeclaredFunction {
    pub(crate) name: *const c_char,
    pub(crate) symbol: *const c_char,
    pub(crate) kind: u32,
    pub(crate) context: u32,
}

/// `weivel_standard_library_service`, declared by hand from `library.h`.
#[repr(C)]
pub(crate) struct DeclaredService {
    pub(crate) id: *const c_char,
    pub(crate) functions: *const DeclaredFunction,
    pub(crate) function_count: usize,
    pub(crate) revision: u32,
    pub(crate) host_only: u32,
}

/// `weivel_standard_library_contract`, declared by hand from `library.h`.
#[repr(C)]
pub(crate) struct DeclaredContract {
    pub(crate) capability: *const c_char,
    pub(crate) revision: u32,
}

/// `weivel_standard_library_made`, declared by hand from `library.h`.
#[repr(C)]
pub(crate) struct DeclaredMade {
    pub(crate) id: *const c_char,
    pub(crate) revision: u32,
}

/// `weivel_standard_library`, declared by hand from `library.h`.
#[repr(C)]
pub(crate) struct DeclaredLibrary {
    pub(crate) size: u32,
    pub(crate) import_name: *const c_char,
    pub(crate) version: *const c_char,
    pub(crate) release: *const c_char,
    pub(crate) services: *const DeclaredService,
    pub(crate) service_count: usize,
    pub(crate) storage: *mut c_void,
    pub(crate) contracts: *const DeclaredContract,
    pub(crate) contract_count: usize,
    pub(crate) described_by: *const c_char,
    pub(crate) made_at_run_time: *const DeclaredMade,
    pub(crate) made_at_run_time_count: usize,
}

impl DeclaredLibrary {
    /// A declaration of nothing, as the standard's reader takes one to fill.
    pub(crate) fn empty() -> DeclaredLibrary {
        DeclaredLibrary {
            size: size_of::<DeclaredLibrary>() as u32,
            import_name: std::ptr::null(),
            version: std::ptr::null(),
            release: std::ptr::null(),
            services: std::ptr::null(),
            service_count: 0,
            storage: std::ptr::null_mut(),
            contracts: std::ptr::null(),
            contract_count: 0,
            described_by: std::ptr::null(),
            made_at_run_time: std::ptr::null(),
            made_at_run_time_count: 0,
        }
    }
}

/// Texts lent to the standard, each kept until the declaration that points at it goes.
#[derive(Default)]
struct Texts(Vec<CString>);

impl Texts {
    fn lend(&mut self, text: &str) -> Result<*const c_char, Answer> {
        let text = CString::new(text).map_err(|_| {
            Answer::Mistake(format!(
                "the declaration's text {text:?} holds a NUL character, so it cannot cross to the standard"
            ))
        })?;
        let pointer = text.as_ptr();
        self.0.push(text);
        Ok(pointer)
    }

    fn lend_some(&mut self, text: Option<&String>) -> Result<*const c_char, Answer> {
        text.map_or(Ok(std::ptr::null()), |text| self.lend(text))
    }
}

/// One [`LibraryDeclaration`] as the standard takes it, with everything it points at.
pub(crate) struct Declared {
    library: DeclaredLibrary,
    _functions: Vec<Vec<DeclaredFunction>>,
    _services: Vec<DeclaredService>,
    _contracts: Vec<DeclaredContract>,
    _made: Vec<DeclaredMade>,
    _texts: Texts,
}

impl Declared {
    /// Lays `declaration` out, refusing a text no C string can hold.
    pub(crate) fn of(declaration: &LibraryDeclaration) -> Result<Declared, Answer> {
        let mut texts = Texts::default();
        let functions = declaration
            .services
            .iter()
            .map(|service| {
                service
                    .functions
                    .iter()
                    .map(|function| {
                        Ok(DeclaredFunction {
                            name: texts.lend(&function.name)?,
                            symbol: texts.lend(&function.symbol)?,
                            kind: FUNCTION_BYTES,
                            context: function.context,
                        })
                    })
                    .collect()
            })
            .collect::<Result<Vec<Vec<_>>, Answer>>()?;
        let services = declaration
            .services
            .iter()
            .zip(&functions)
            .map(|(service, functions)| {
                Ok(DeclaredService {
                    id: texts.lend(&service.id)?,
                    functions: first_of(functions),
                    function_count: functions.len(),
                    revision: service.revision,
                    host_only: u32::from(service.host_only),
                })
            })
            .collect::<Result<Vec<_>, Answer>>()?;
        let contracts = declaration
            .contracts
            .iter()
            .map(|contract| {
                Ok(DeclaredContract {
                    capability: texts.lend(&contract.capability)?,
                    revision: contract.revision,
                })
            })
            .collect::<Result<Vec<_>, Answer>>()?;
        let made = declaration
            .made_at_run_time
            .iter()
            .map(|made| {
                Ok(DeclaredMade {
                    id: texts.lend(&made.id)?,
                    revision: made.revision,
                })
            })
            .collect::<Result<Vec<_>, Answer>>()?;
        let library = DeclaredLibrary {
            import_name: texts.lend(&declaration.import_name)?,
            version: texts.lend(&declaration.version)?,
            release: texts.lend_some(declaration.release.as_ref())?,
            services: first_of(&services),
            service_count: services.len(),
            contracts: first_of(&contracts),
            contract_count: contracts.len(),
            described_by: texts.lend_some(declaration.described_by.as_ref())?,
            made_at_run_time: first_of(&made),
            made_at_run_time_count: made.len(),
            ..DeclaredLibrary::empty()
        };
        Ok(Declared {
            library,
            _functions: functions,
            _services: services,
            _contracts: contracts,
            _made: made,
            _texts: texts,
        })
    }

    /// Where the standard reads it, valid while this value lives.
    pub(crate) fn address(&self) -> *const c_void {
        (&raw const self.library).cast()
    }
}

/// The address of a list's first element, NULL for an empty one.
fn first_of<T>(items: &[T]) -> *const T {
    if items.is_empty() {
        std::ptr::null()
    } else {
        items.as_ptr()
    }
}
