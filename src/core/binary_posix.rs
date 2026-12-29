//! The library calls on `dlopen`, `dlsym` and `dlclose`.

use std::ffi::{CStr, CString, OsStr, OsString, c_char, c_int, c_void};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::PluginRefusal;

const RTLD_NOW: c_int = 2;
#[cfg(target_os = "macos")]
const RTLD_LOCAL: c_int = 4;
#[cfg(not(target_os = "macos"))]
const RTLD_LOCAL: c_int = 0;
#[cfg(target_os = "macos")]
const RTLD_NODELETE: c_int = 0x80;
#[cfg(not(target_os = "macos"))]
const RTLD_NODELETE: c_int = 0x1000;

/// The bytes the system takes of a path, its closing NUL among them.
#[cfg(target_os = "macos")]
const LONGEST_PATH: usize = 1024;
#[cfg(not(target_os = "macos"))]
const LONGEST_PATH: usize = 4096;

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

/// Keeps the open library `handle`, opened as `name`, mapped after its close, or answers `false` when `name` opens
/// another library by now.
///
/// @implNote Rust's standard library, a copy of which each Rust library has, gives the system a function to run as a
/// thread ends, and glibc unmaps the library without taking that function back.
pub(super) fn keep_mapped(name: &OsStr, handle: *mut c_void) -> bool {
    let kept = open_with(Path::new(name), RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE);
    kept.is_some_and(|kept| close(kept) && kept == handle)
}

/// The name to open the plugin's file now at `path` by, which no other file has. A path without a `/`, which the loader
/// looks for in places of its own, stays as it is.
///
/// @implNote the loader answers a name it knows with the library it has mapped under it, whatever file is there now.
pub(super) fn plugin_name(path: &Path) -> Result<OsString, PluginRefusal> {
    let bytes = path.as_os_str().as_bytes();
    let Some(slash) = bytes.iter().rposition(|byte| *byte == b'/') else {
        return Ok(path.as_os_str().to_owned());
    };
    let file = path.metadata().map_err(|_| PluginRefusal::NotALibrary)?;
    let name = named(bytes, slash + 1, file.dev(), file.ino());
    if name.len() >= LONGEST_PATH {
        return Err(PluginRefusal::PathTooLong);
    }
    Ok(OsString::from_vec(name))
}

/// `path` with its file's device and number after the first `directory` bytes, the highest bit first, `./` for each 1
/// and `/` for each 0, which lead nowhere else. The C host writes the same name.
fn named(path: &[u8], directory: usize, device: u64, number: u64) -> Vec<u8> {
    let bits = (u128::from(device) << 64) | u128::from(number);
    let (directory, file_name) = path.split_at(directory);
    let mut name = directory.to_vec();
    for at in (0..u128::BITS).rev() {
        let is_one = (bits >> at) & 1 == 1;
        name.extend_from_slice(if is_one { b"./" } else { b"/" });
    }
    name.extend_from_slice(file_name);
    name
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugins_file_is_named_by_the_bits_of_its_device_and_its_number() {
        let of_number_five = format!("a/{}.//./p.so", "/".repeat(125));
        assert_eq!(named(b"a/p.so", 2, 0, 5), of_number_five.as_bytes());
        let of_device_one = format!("a/{}./{}p.so", "/".repeat(63), "/".repeat(64));
        assert_eq!(named(b"a/p.so", 2, 1, 0), of_device_one.as_bytes());
    }
}
