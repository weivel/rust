//! This program's own `dlopen`, through which a test acts just before a library is opened, or has another one opened.

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

const RTLD_NODELETE: c_int = if cfg!(target_os = "macos") {
    0x80
} else {
    0x1000
};
/// Has `dlsym` pass over this program's own definition.
const RTLD_NEXT: *mut c_void = std::ptr::without_provenance_mut(usize::MAX);

unsafe extern "C" {
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

type Open = unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void;

/// How a library is opened.
#[derive(Clone, Copy)]
pub struct How(c_int);

impl How {
    /// Whether the library stays loaded after its close.
    pub fn is_to_keep(self) -> bool {
        self.0 & RTLD_NODELETE != 0
    }
}

/// Runs before each opening, and answers the library to open instead, if another.
type BeforeOpening = Box<dyn FnMut(How) -> Option<PathBuf>>;

thread_local! {
    static BEFORE_OPENING: RefCell<Option<BeforeOpening>> = const { RefCell::new(None) };
}

/// Runs `body`, with `before` run at each opening of a library on this thread meanwhile.
pub fn with<T>(
    before: impl FnMut(How) -> Option<PathBuf> + 'static,
    body: impl FnOnce() -> T,
) -> T {
    BEFORE_OPENING.set(Some(Box::new(before)));
    let answer = body();
    BEFORE_OPENING.set(None);
    answer
}

fn opened_instead(how: How) -> Option<CString> {
    let library = BEFORE_OPENING.with_borrow_mut(|before| before.as_mut()?(how))?;
    Some(CString::new(library.as_os_str().as_bytes()).expect("a path has no NUL"))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dlopen(path: *const c_char, how: c_int) -> *mut c_void {
    let instead = opened_instead(How(how));
    let path = instead.as_ref().map_or(path, |instead| instead.as_ptr());
    // SAFETY: the system's `dlopen` has this signature, and the path is the caller's or lives across the call.
    unsafe {
        let next = dlsym(RTLD_NEXT, c"dlopen".as_ptr());
        std::mem::transmute::<*mut c_void, Open>(next)(path, how)
    }
}
