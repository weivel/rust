//! What a plugin leaves behind: an entry the host let go of is freed, and its library closed, on a thread of the
//! seam's own, each step noted with the plugin's name, so a program that ends can wait for them and say what is left.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::locked;
use crate::core::binary::oldest_closing;

const POLL: Duration = Duration::from_millis(1);

/// How many calls a plugin made into a host's side of the seam are running now, which a plugin's library is never
/// closed under, since each returns into that library's code.
static CALLS_FROM_PLUGINS: AtomicUsize = AtomicUsize::new(0);

/// Counts one call a plugin made into the host's side while it runs.
pub(super) struct CallFromAPlugin;

impl CallFromAPlugin {
    pub(super) fn enter() -> CallFromAPlugin {
        CALLS_FROM_PLUGINS.fetch_add(1, Ordering::AcqRel);
        CallFromAPlugin
    }
}

impl Drop for CallFromAPlugin {
    fn drop(&mut self) {
        CALLS_FROM_PLUGINS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// How far the retiring of one entry is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The host still holds the entry, or a call its plugin made does.
    Held,
    AwaitingCalls,
    Freeing,
    Unloading,
}

struct NotedEntry {
    /// The plugin, in the words a warning names it by.
    plugin: String,
    step: Step,
    /// When it came to its step.
    since: Instant,
}

/// Every entry a host loaded whose library is not closed yet, in the order they were loaded.
static ENTRIES: Mutex<BTreeMap<u64, NotedEntry>> = Mutex::new(BTreeMap::new());

/// One entry a host loaded, noted until its library is closed.
pub(super) struct EntryNote(u64);

impl EntryNote {
    /// Notes an entry of the library at `path`, which names it until [`EntryNote::name`] does.
    pub(super) fn of(path: &Path) -> EntryNote {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let noted = NotedEntry {
            plugin: format!("the plugin of {}", path.display()),
            step: Step::Held,
            since: Instant::now(),
        };
        locked(&ENTRIES).insert(id, noted);
        EntryNote(id)
    }

    /// Names the entry by the `import_name` of a plugin it activates.
    pub(super) fn name(&self, import_name: &str) {
        self.change(|noted| noted.plugin = format!("the plugin {import_name}"));
    }

    fn reach(&self, step: Step) {
        self.change(|noted| {
            noted.step = step;
            noted.since = Instant::now();
        });
    }

    fn change(&self, change: impl FnOnce(&mut NotedEntry)) {
        if let Some(noted) = locked(&ENTRIES).get_mut(&self.0) {
            change(noted);
        }
    }

    /// Another note of the same entry, for what outlives the one who noted it.
    pub(super) fn again(&self) -> EntryNote {
        EntryNote(self.0)
    }

    fn forget(self) {
        locked(&ENTRIES).remove(&self.0);
    }
}

/// An entry the host let go of, which its plugin's `free` ends and whose library goes after it.
pub(super) struct Retired {
    pub(super) note: EntryNote,
    pub(super) free: Box<dyn FnOnce() + Send>,
    pub(super) unload: Box<dyn FnOnce() + Send>,
}

impl Retired {
    fn free_and_unload(self) {
        self.note.reach(Step::Freeing);
        (self.free)();
        self.note.reach(Step::Unloading);
        (self.unload)();
        self.note.forget();
    }
}

/// Has the seam's own thread free `retired` and close its library once no call a plugin made into the host is running,
/// so neither runs inside a call that will return into the library's code.
pub(super) fn retire(retired: Retired) {
    static RETIRING: OnceLock<Mutex<Sender<Retired>>> = OnceLock::new();
    let sender = RETIRING.get_or_init(|| {
        let (sender, receiving) = channel::<Retired>();
        let started = std::thread::Builder::new()
            .name("weivel-seam-retire".to_owned())
            .spawn(move || {
                for retired in receiving {
                    while is_a_plugin_calling() {
                        std::thread::sleep(POLL);
                    }
                    retired.free_and_unload();
                }
            });
        if started.is_err() {
            eprintln!("weivel: the seam's retiring thread could not be started, so retired entries stay loaded");
        }
        Mutex::new(sender)
    });
    retired.note.reach(Step::AwaitingCalls);
    if let Err(unsent) = locked(sender).send(retired) {
        unsent.0.note.again().forget();
        std::mem::forget(unsent.0);
    }
}

fn is_a_plugin_calling() -> bool {
    CALLS_FROM_PLUGINS.load(Ordering::Acquire) > 0
}

/// Waits at most `longest` until no call a plugin made into the host is running and every entry the host let go of is
/// freed and its library closed, answering whether that came.
pub(crate) fn await_the_retired(longest: Duration) -> bool {
    let since = Instant::now();
    while is_a_plugin_calling() || is_any_retiring() {
        if since.elapsed() >= longest {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

fn is_any_retiring() -> bool {
    locked(&ENTRIES)
        .values()
        .any(|noted| noted.step != Step::Held)
}

/// Whether a plugin's library has been unloading for `longest` and may keep whatever else this process unloads waiting.
///
/// @implNote the platform's loader unloads one library at a time, so a library that began to unload before the
/// plugin's is the one that goes on, and the plugin's only waits for it.
pub(crate) fn is_held_by_a_plugins_library(longest: Duration) -> bool {
    let began = locked(&ENTRIES)
        .values()
        .find(|noted| noted.step == Step::Unloading)
        .map(|noted| noted.since);
    began.is_some_and(|began| {
        began.elapsed() >= longest && oldest_closing().is_some_and(|oldest| oldest >= began)
    })
}

/// What plugins left that has not ended, `None` when nothing is known of. A call into the host is counted for no plugin
/// in particular, so one that does not return is told of every plugin whose library is still loaded.
pub(crate) fn what_plugins_left() -> Option<String> {
    let entries = locked(&ENTRIES);
    let ending = entries.values().find_map(|noted| match noted.step {
        Step::Held | Step::AwaitingCalls => None,
        Step::Freeing => Some(format!(
            "a thread {} started, or the drop of its entry, has not ended",
            noted.plugin
        )),
        Step::Unloading => Some(format!(
            "the library of {} has not finished unloading",
            noted.plugin
        )),
    });
    ending.or_else(|| {
        let plugins: Vec<&str> = entries
            .values()
            .map(|noted| noted.plugin.as_str())
            .collect();
        (is_a_plugin_calling() && !plugins.is_empty()).then(|| {
            format!(
                "a call into the host has not returned, made by {}",
                plugins.join(" or ")
            )
        })
    })
}
