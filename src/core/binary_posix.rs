//! The library calls on `dlopen`, `dlsym` and `dlclose`.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const RTLD_NOW: c_int = 2;
#[cfg(target_os = "macos")]
const RTLD_LOCAL: c_int = 4;
#[cfg(not(target_os = "macos"))]
const RTLD_LOCAL: c_int = 0;
#[cfg(target_os = "macos")]
const RTLD_NODELETE: c_int = 0x80;
#[cfg(not(target_os = "macos"))]
const RTLD_NODELETE: c_int = 0x1000;

// glibc before 2.34 keeps the loader in `libdl`; from 2.34 that library is an empty stub, so naming it costs nothing.
#[cfg_attr(all(target_os = "linux", target_env = "gnu"), link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

pub(super) fn open(path: &Path) -> Option<*mut c_void> {
    open_with(path, RTLD_NOW | RTLD_LOCAL)
}

/// Keeps the open library `name` mapped after its close.
///
/// @implNote Rust's standard library, a copy of which each Rust library has, gives the system a function to run as a
/// thread ends, and glibc unmaps the library without taking that function back.
pub(super) fn keep_mapped(name: &Path) -> bool {
    open_with(name, RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE).is_some_and(close)
}

/// A file by its device and its number on it, which no other file is given while a library of it is mapped.
type FileIdentity = (u64, u64);

/// The files that were at each path [`name_of_the_file_at`] was asked of, oldest first.
static FILES: Mutex<BTreeMap<PathBuf, Vec<FileIdentity>>> = Mutex::new(BTreeMap::new());

/// Which of the files that were at `path`, counted from one, `file` is.
fn turn_of(file: FileIdentity, path: &Path) -> usize {
    let mut files = FILES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let files = files.entry(path.to_owned()).or_default();
    let earlier = files.iter().position(|known| *known == file);
    earlier.unwrap_or_else(|| {
        files.push(file);
        files.len() - 1
    }) + 1
}

/// The name to open the file now at `path` by, written with as many `.` as files were there, or `None` when none is.
/// One without a `/`, which the loader looks for in places of its own, stays as it is.
///
/// @implNote the loader answers a name it knows with the library it has mapped under it, whatever file is there now.
pub(super) fn name_of_the_file_at(path: &Path) -> Option<PathBuf> {
    if !path.as_os_str().as_bytes().contains(&b'/') {
        return Some(path.to_owned());
    }
    let file = path.metadata().ok()?;
    let mut name = path.parent()?.to_owned();
    name.extend(std::iter::repeat_n(
        ".",
        turn_of((file.dev(), file.ino()), path),
    ));
    Some(name.join(path.file_name()?))
}

fn open_with(path: &Path, flags: c_int) -> Option<*mut c_void> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is NUL-terminated and outlives the call.
    let handle = unsafe { dlopen(path.as_ptr(), flags) };
    (!handle.is_null()).then_some(handle)
}

pub(super) fn find(handle: *mut c_void, name: &CStr) -> *mut c_void {
    // SAFETY: `handle` came from `dlopen` and is still open; `name` is NUL-terminated.
    unsafe { dlsym(handle, name.as_ptr()) }
}

pub(super) fn close(handle: *mut c_void) -> bool {
    // SAFETY: `handle` came from `dlopen` and is closed exactly once.
    unsafe { dlclose(handle) == 0 }
}
