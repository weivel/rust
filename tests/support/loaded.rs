//! Whether this process has a library loaded, asked of the system.

use std::path::Path;

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(path: *const u16) -> *mut std::ffi::c_void;
}

#[cfg(windows)]
pub fn is_loaded(library: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = library.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path ends with a zero and lives across the call, which takes no reference to the library.
    !unsafe { GetModuleHandleW(path.as_ptr()) }.is_null()
}

#[cfg(unix)]
unsafe extern "C" {
    fn dlopen(path: *const std::ffi::c_char, how: std::ffi::c_int) -> *mut std::ffi::c_void;
    fn dlclose(library: *mut std::ffi::c_void) -> std::ffi::c_int;
}

#[cfg(unix)]
const LAZY: std::ffi::c_int = 1;

/// Loads the library for as long as the process lives.
#[cfg(unix)]
pub fn load_for_good(library: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(library.as_os_str().as_bytes()).expect("a path has no NUL");
    // SAFETY: the path lives across the call, and what the call answers is never given back.
    let loaded = unsafe { dlopen(path.as_ptr(), LAZY) };
    assert!(!loaded.is_null(), "{} loads", library.display());
}

#[cfg(unix)]
pub fn is_loaded(library: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    const ONLY_IF_LOADED: std::ffi::c_int = if cfg!(target_os = "macos") { 0x10 } else { 4 };
    let path = std::ffi::CString::new(library.as_os_str().as_bytes()).expect("a path has no NUL");
    // SAFETY: the path lives across the call, and what the call answers is given back at once.
    unsafe {
        let found = dlopen(path.as_ptr(), LAZY | ONLY_IF_LOADED);
        !found.is_null() && dlclose(found) == 0
    }
}
