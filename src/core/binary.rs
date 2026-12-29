//! A shared library opened by path with the platform's own loader, declared by hand so the crate links nothing for it.

use std::ffi::{CStr, c_void};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::Instant;

#[cfg(unix)]
#[path = "binary_posix.rs"]
mod platform;
#[cfg(windows)]
#[path = "binary_windows.rs"]
mod platform;

/// A library being closed.
#[derive(Clone, Copy)]
pub(crate) struct Closing {
    pub(crate) since: Instant,
    pub(crate) by: ThreadId,
}

/// Held while a library is closed. Whoever ends the process never takes it, since a library that hangs keeps it.
///
/// @implNote the platform's loader unloads one library at a time but tells nobody whose turn it is, so the turn is
/// taken here, where it can be noted.
static TURN: Mutex<()> = Mutex::new(());

/// The library whose turn it is.
static CLOSING: Mutex<Option<Closing>> = Mutex::new(None);

fn closing() -> MutexGuard<'static, Option<Closing>> {
    CLOSING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The one library being closed now, not one that waits for it, `None` when none is.
pub(crate) fn closing_now() -> Option<Closing> {
    *closing()
}

/// Runs `close` once no other thread closes a library. One closed from within another's unload, on its thread, is part
/// of that one's turn.
fn in_turn(close: impl FnOnce() -> bool) -> bool {
    let by = std::thread::current().id();
    if closing_now().is_some_and(|closing| closing.by == by) {
        return close();
    }
    let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *closing() = Some(Closing {
        since: Instant::now(),
        by,
    });
    let is_closed = close();
    *closing() = None;
    is_closed
}

/// How often a plugin's library is opened while other files take its place.
const TRIES: usize = 16;

/// Why a plugin's library is not opened.
pub(crate) enum PluginRefusal {
    NotALibrary,
    #[cfg_attr(windows, allow(dead_code))]
    PathTooLong,
    NoSymbol,
}

/// An open shared library, closed when dropped or by [`SharedLibrary::close`].
pub(crate) struct SharedLibrary {
    handle: *mut c_void,
}

// SAFETY: a library handle names process-wide state that the platform's loader guards itself.
unsafe impl Send for SharedLibrary {}
// SAFETY: as above; looking up a symbol through a shared handle is thread-safe on every supported loader.
unsafe impl Sync for SharedLibrary {}

impl SharedLibrary {
    /// Opens the library at `path`, or answers `None` when it is no library this process can load.
    pub(crate) fn open(path: &Path) -> Option<SharedLibrary> {
        if path.as_os_str().is_empty() {
            return None;
        }
        let handle = platform::open(path)?;
        Some(SharedLibrary { handle })
    }

    /// Opens the plugin's library that is at `path` now, though one that was there before may still be mapped, and
    /// answers it with the address of its `symbol`. A thread that ran its code may end after its close.
    pub(crate) fn open_plugin(
        path: &Path,
        symbol: &CStr,
    ) -> Result<(SharedLibrary, *mut c_void), PluginRefusal> {
        for _ in 0..TRIES {
            let name = platform::plugin_name(path)?;
            let library =
                SharedLibrary::open(Path::new(&name)).ok_or(PluginRefusal::NotALibrary)?;
            let is_replaced = platform::plugin_name(path)? != name;
            if is_replaced {
                continue;
            }
            let address = library.symbol(symbol).ok_or(PluginRefusal::NoSymbol)?;
            if platform::keep_mapped(&name, library.handle) {
                return Ok((library, address));
            }
        }
        Err(PluginRefusal::NotALibrary)
    }

    /// The address of the exported symbol `name`, or `None` when the library exports none of that name.
    pub(crate) fn symbol(&self, name: &CStr) -> Option<*mut c_void> {
        let address = platform::find(self.handle, name);
        (!address.is_null()).then_some(address)
    }

    /// Closes the library now, answering whether the platform's loader closed it.
    pub(crate) fn close(mut self) -> bool {
        let handle = std::mem::replace(&mut self.handle, std::ptr::null_mut());
        in_turn(|| platform::close(handle))
    }
}

impl Drop for SharedLibrary {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            in_turn(|| platform::close(self.handle));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_library_closed_from_within_anothers_unload_is_part_of_its_turn() {
        let (done, ended) = channel();
        std::thread::spawn(move || {
            let this = std::thread::current().id();
            in_turn(|| {
                let outer = closing_now().map(|closing| closing.since);
                let is_closed = in_turn(|| true);
                let after = closing_now();
                let _ = done.send(
                    is_closed
                        && after.is_some_and(|closing| closing.by == this)
                        && after.map(|closing| closing.since) == outer,
                );
                true
            });
        });
        assert_eq!(ended.recv_timeout(Duration::from_secs(20)), Ok(true));
    }

    #[test]
    fn a_library_that_waits_for_its_turn_is_not_the_one_being_closed() {
        let (began, beginning) = channel();
        let (release, released) = channel::<()>();
        let first = std::thread::spawn(move || {
            in_turn(|| {
                let _ = began.send(());
                released.recv().is_ok()
            })
        });
        beginning.recv().expect("the first has its turn");
        let second = std::thread::spawn(|| {
            let since = Instant::now();
            in_turn(|| closing_now().is_some_and(|closing| closing.since > since))
        });
        std::thread::sleep(Duration::from_millis(50));
        let by = closing_now().map(|closing| closing.by);
        assert_eq!(by, Some(first.thread().id()));
        release.send(()).expect("the first still waits");
        assert!(first.join().expect("the first ends"));
        assert!(second.join().expect("the second ends"));
    }
}
