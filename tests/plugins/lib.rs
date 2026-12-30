//! The test plugins the suite loads across the plugin seam, each exported under a symbol of its own, so one library
//! carries every plugin a test hosts. Each writes what it saw to the host's log, where the suite reads it.

use std::sync::{Arc, Mutex, OnceLock};

use weivel_rust::context::{
    Context, Object, Pending, PluginEvent, ServiceRegistration, WantLimits, address_of,
};
use weivel_rust::core::LogLevel;
use weivel_rust::host::{
    BoundDefinition, Entry, Finished, Inputs, Tree, TreeDefinition, Value, plugin_thread,
};
use weivel_rust::standard::Json;

use relay::{RELAY_ID, Relay, relay_step};

/// The typed view both the suite and these plugins compile, so either side can read the other's object.
#[repr(C)]
pub struct Probe {
    pub size: u32,
    pub value: u64,
}

/// The id the providing plugin registers its probe under.
pub const PLUGIN_PROBE: &str = "provider:probe";

/// The id the suite registers its own probe under, as a host service.
pub const HOST_PROBE: &str = "host:probe";

/// What the providing plugin's probe carries.
pub const PLUGIN_PROBE_VALUE: u64 = 0x5EA4;

/// How long the owning plugin's long log line is, past any fixed buffer a table could have carried.
pub const LONG_TEXT_LENGTH: usize = 4096;

fn finished(outcome: Result<(), String>) -> Pending<Finished> {
    Pending::settled(outcome)
}

fn write(context: &Context, text: String) {
    context.log().write(LogLevel::INFO, text);
}

/// Registers a probe of its own and gets the suite's, writing both addresses to the log.
#[derive(Default)]
pub struct Providing;

impl Entry for Providing {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let probe: Object = Arc::new(Probe {
            size: size_of::<Probe>() as u32,
            value: PLUGIN_PROBE_VALUE,
        });
        let registered_at = address_of(&probe);
        if let Err(refused) = context.register(PLUGIN_PROBE, probe) {
            return finished(Err(format!("the probe was not registered: {refused}")));
        }
        write(context, format!("registered {registered_at}"));
        match context.get(HOST_PROBE) {
            Ok(object) => write(context, format!("got {}", address_of(&object))),
            Err(refused) => {
                return finished(Err(format!("the host's probe was not got: {refused}")));
            }
        }
        finished(Ok(()))
    }
}

/// Tells the default entry how its plugin leaves, a word of [`Ending`]'s.
pub const LEAVES_VARIABLE: &str = "WEIVEL_TEST_PLUGIN_LEAVES";

/// Past the 1500 milliseconds the test bounds the run's end by, and well before the second of last words is over.
const LATE: std::time::Duration = std::time::Duration::from_millis(1600);

/// The default entry, the one the command line can load: [`Providing`] unless `LEAVES_VARIABLE` says how it leaves:
/// `held`, its deactivate never returning once it said on standard output that it runs; `slowly`, after two
/// seconds; `running`, a thread of it going on; `quietly`, at once; `late`, a little past the test's bound, a
/// thread of it filling standard error for good meanwhile, its entry's drop then never returning; `lingering`, its
/// entry going only a while after the run ended and its library's own end then never returning; `exiting`, the
/// program's exit never returning once it said so on standard output; `working`, a thread it had [`plugin_thread`]
/// start going on; `dropping`, its entry's drop never returning once it said on standard output that it runs;
/// `polling`, three such threads asking the host for a service again and again, its library's own end never
/// returning; `writing`, such a thread writing to the host's log until nobody reads it; `printing`, a character of
/// it still in the C library's standard output; `unloading`, its library's own end never returning from the start;
/// `unload` with words such as `plan=4000 alpha=forever`, each copy of this library taking that many milliseconds
/// to unload, by the name of the plugin it is or `plan` for a library of the plan, which a plugin's entry lets
/// begin first. With `activating` its activate never returns, and with `acting` its action `wave`, each once it
/// said on standard output that it runs. With `serving` it provides a relay whose `wait` says so and never returns,
/// which it calls in another program with `calling`.
#[derive(Default)]
pub struct Ending;

impl Drop for Ending {
    fn drop(&mut self) {
        if leaves("lingering") {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if unloading_of("plan").is_some() {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        if leaves("dropping") {
            hang_saying("drop");
        }
        if leaves("late") {
            hang();
        }
    }
}

fn leaves(how: &str) -> bool {
    std::env::var(LEAVES_VARIABLE).is_ok_and(|asked| asked == how)
}

fn hang() {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Writes until nobody reads any more, and then waits for that for good, whoever else writes there with it.
fn fill_standard_error() {
    use std::io::Write;
    while std::io::stderr().write_all(&[b'.'; 1024]).is_ok() {}
}

/// Keeps this library loaded once the program let it go, so a thread it leaves still has its code.
#[cfg(windows)]
fn stay_loaded() {
    const FROM_ADDRESS_AND_PINNED: u32 = 4 | 1;
    let mut library = std::ptr::null_mut();
    // SAFETY: the address lies in this library, and the pointer is to a live value the call fills.
    let is_kept = unsafe {
        GetModuleHandleExW(
            FROM_ADDRESS_AND_PINNED,
            stay_loaded as *const (),
            &mut library,
        )
    };
    assert!(is_kept != 0, "the library could not be kept loaded");
}

/// Keeps this library loaded once the program let it go, so a thread it leaves still has its code.
#[cfg(unix)]
fn stay_loaded() {
    const NOW: std::ffi::c_int = 2;
    const NEVER_UNLOADED: std::ffi::c_int = if cfg!(target_os = "macos") {
        0x80
    } else {
        0x1000
    };
    let mut found = [std::ptr::null::<std::ffi::c_char>(); 4];
    // SAFETY: the array has the four pointers of a `Dl_info`, whose first is the library's path once the call found it.
    let is_kept = unsafe {
        dladdr(stay_loaded as *const (), &mut found) != 0
            && !dlopen(found[0], NOW | NEVER_UNLOADED).is_null()
    };
    assert!(is_kept, "the library could not be kept loaded");
}

/// Makes the program's own exit hang. On Windows a library's `atexit` runs as it is unloaded, under the loader's lock,
/// where the thread that would hear a terminate signal waits; the program's runs before that lock is taken.
fn hang_at_the_programs_exit() {
    #[cfg(windows)]
    use _crt_atexit as at_the_programs_exit;
    #[cfg(unix)]
    use atexit as at_the_programs_exit;
    stay_loaded();
    // SAFETY: the library stays loaded, so the handler's code is there when it is called.
    unsafe { at_the_programs_exit(hang_at_the_programs_own_exit) };
}

fn hang_saying(what: &str) {
    println!("{what} runs");
    hang();
}

impl Entry for Ending {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        if std::env::var_os(LEAVES_VARIABLE).is_none() {
            return Providing.activate(context);
        }
        let _ = PLUGIN.set(context.manifest().import_name.clone());
        if leaves("running") {
            stay_loaded();
            std::thread::spawn(hang);
        }
        if leaves("working") {
            plugin_thread(hang).expect("the thread is started");
        }
        if leaves("polling") {
            // SAFETY: the handler lies in this library, whose unload runs it before the code goes.
            unsafe { atexit(hang_at_an_exit) };
            for _ in 0..3 {
                let polling = context.clone();
                plugin_thread(move || {
                    loop {
                        let _ = polling.get(HOST_PROBE);
                    }
                })
                .expect("the thread is started");
            }
        }
        if leaves("writing") {
            let writing = context.clone();
            plugin_thread(move || {
                loop {
                    write(&writing, "x".repeat(LONG_TEXT_LENGTH));
                }
            })
            .expect("the thread is started");
        }
        if leaves("serving") {
            let methods = Relay::new("alpha".to_owned(), |_| ())
                .methods()
                .with("wait", |_| {
                    hang_saying("wait");
                    Ok(None)
                });
            context
                .provide(RELAY_ID, Arc::new(methods))
                .expect("the relay is provided");
        }
        if leaves("calling") {
            let step = [("wait".to_owned(), Json::Number(5.0))].into();
            relay_step(context, &step, &Mutex::default());
        }
        if leaves("activating") {
            hang_saying("activate");
        }
        finished(Ok(()))
    }

    fn deactivate(&self) -> Option<Pending<Finished>> {
        if leaves("held") {
            hang_saying("deactivate");
        }
        if leaves("printing") {
            // SAFETY: the call takes a number.
            unsafe { putchar(b'!'.into()) };
        }
        if leaves("exiting") {
            hang_at_the_programs_exit();
        }
        if leaves("late") {
            std::thread::spawn(fill_standard_error);
            std::thread::sleep(LATE);
        }
        if leaves("lingering") {
            // SAFETY: the handler lies in this library, whose unload runs it before the code goes.
            unsafe { atexit(hang_at_an_exit) };
        }
        if leaves("slowly") {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        None
    }

    fn actions(&self) -> weivel_rust::host::Methods {
        weivel_rust::host::Methods::new().with("wave", |_| {
            if leaves("acting") {
                hang_saying("wave");
            }
            Ok(None)
        })
    }
}

extern "C" fn hang_at_an_exit() {
    hang();
}

/// The plugin this copy of the library is, none for a library of the plan.
static PLUGIN: OnceLock<String> = OnceLock::new();

/// How long the copy of the library that `who` is takes to unload, of `LEAVES_VARIABLE`'s `unload <who>=<how long>...`.
fn unloading_of(who: &str) -> Option<String> {
    let asked = std::env::var(LEAVES_VARIABLE).ok()?;
    asked
        .strip_prefix("unload ")?
        .split(' ')
        .find_map(|word| word.strip_prefix(who)?.strip_prefix('='))
        .map(str::to_owned)
}

extern "C" fn unload_as_asked() {
    let who = PLUGIN.get().map_or("plan", String::as_str);
    let Some(asked) = unloading_of(who) else {
        return;
    };
    println!("{who} unloads");
    match asked.parse() {
        Ok(milliseconds) => std::thread::sleep(std::time::Duration::from_millis(milliseconds)),
        Err(_) => hang(),
    }
    println!("{who} unloaded");
}

extern "C" fn hang_at_the_programs_own_exit() {
    hang_saying("exit");
}

unsafe extern "C" {
    fn atexit(handler: extern "C" fn()) -> std::ffi::c_int;
    fn putchar(character: std::ffi::c_int) -> std::ffi::c_int;
    #[cfg(windows)]
    fn _crt_atexit(handler: extern "C" fn()) -> std::ffi::c_int;
    #[cfg(unix)]
    fn dladdr(address: *const (), found: *mut [*const std::ffi::c_char; 4]) -> std::ffi::c_int;
    #[cfg(unix)]
    fn dlopen(path: *const std::ffi::c_char, how: std::ffi::c_int) -> *mut std::ffi::c_void;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleExW(
        how: u32,
        address: *const (),
        library: *mut *mut std::ffi::c_void,
    ) -> std::ffi::c_int;
}

/// The one bytes function this library declares when a test loads it as a library of a plan, which nobody calls.
#[unsafe(no_mangle)]
pub extern "C" fn lasting_nothing() -> std::ffi::c_int {
    1
}

/// What frees a bytes function's answer, which a declaration of one names.
#[unsafe(no_mangle)]
pub extern "C" fn lasting_release() {}

/// An entry symbol that answers no table.
#[unsafe(no_mangle)]
pub extern "C" fn tableless_entry() -> *const std::ffi::c_void {
    std::ptr::null()
}

/// Run by the system as it loads this library: with `LEAVES_VARIABLE` saying `unloading`, the library's own end never
/// returns, which a run that loaded it as a library of its plan comes to once `stop` answered; saying `unload`, it
/// takes as long as that says.
#[used]
#[cfg_attr(windows, unsafe(link_section = ".CRT$XCU"))]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__DATA,__mod_init_func"))]
#[cfg_attr(
    all(unix, not(target_os = "macos")),
    unsafe(link_section = ".init_array")
)]
static AT_LOAD: extern "C" fn() = {
    extern "C" fn at_load() {
        if leaves("unloading") {
            // SAFETY: the handler lies in this library, whose unload runs it before the code goes.
            unsafe { atexit(hang_at_an_exit) };
        }
        if std::env::var(LEAVES_VARIABLE).is_ok_and(|asked| asked.starts_with("unload ")) {
            // SAFETY: as above.
            unsafe { atexit(unload_as_asked) };
        }
    }
    at_load
};

/// Wants the providing plugin's probe and writes the address its want settles with, and the ids it may reach.
#[derive(Default)]
pub struct Consuming;

impl Entry for Consuming {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let writing = context.clone();
        context
            .want(PLUGIN_PROBE, WantLimits::unbounded())
            .settlement()
            .on_settled(move |settled| match settled {
                Ok(object) => write(&writing, format!("got {}", address_of(object))),
                Err(refused) => write(&writing, format!("not got {refused}")),
            });
        match context.ids() {
            Ok(ids) => write(context, format!("ids {}", ids.join(","))),
            Err(refused) => write(context, format!("no ids {refused}")),
        }
        finished(Ok(()))
    }
}

/// Panics in its activate.
#[derive(Default)]
pub struct Panicking;

impl Entry for Panicking {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        panic!("the test plugin's activate panics on purpose");
    }
}

/// Registers a feed awaiting releases, reaches for what it may not, writes a long line, and unregisters its feed in
/// its deactivate, hearing once every holder let go.
#[derive(Default)]
pub struct Owning {
    registration: Mutex<Option<ServiceRegistration>>,
    context: Mutex<Option<Context>>,
}

impl Entry for Owning {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let listening = context.clone();
        context.listen(move |event| match event {
            PluginEvent::HoldingsReleased { id, .. } => {
                write(&listening, format!("holdings released {id}"))
            }
            PluginEvent::ReachRefused { id, refusal, .. } => write(
                &listening,
                format!("reach refused {id} {:?}", refusal.subject),
            ),
            _ => {}
        });
        match context.register_awaiting_releases("owner:feed", Arc::new(())) {
            Ok(registration) => *self.registration.lock().unwrap() = Some(registration),
            Err(refused) => {
                return finished(Err(format!("the feed was not registered: {refused}")));
            }
        }
        match context.get("nobody:here") {
            Ok(_) => write(context, "got what it may not".to_owned()),
            Err(refused) => write(context, format!("refused {refused}")),
        }
        write(context, "x".repeat(LONG_TEXT_LENGTH));
        *self.context.lock().unwrap() = Some(context.clone());
        finished(Ok(()))
    }

    fn deactivate(&self) -> Option<Pending<Finished>> {
        let context = self.context.lock().unwrap().clone();
        let registration = self.registration.lock().unwrap().take();
        if let (Some(context), Some(registration)) = (context, registration) {
            write(&context, "deactivating".to_owned());
            if let Err(refused) = registration.unregister() {
                return Some(finished(Err(format!(
                    "the feed was not unregistered: {refused}"
                ))));
            }
        }
        Some(finished(Ok(())))
    }
}

/// Gets what its manifest names first and lets go of it as soon as it is revoked awaiting its release.
#[derive(Default)]
pub struct Holding;

impl Entry for Holding {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let Some(wanted) = context
            .manifest()
            .services_consumed
            .first()
            .map(|want| want.id.clone())
        else {
            return finished(Err("the holder consumes nothing".to_owned()));
        };
        let listening = context.clone();
        context.listen(move |event| {
            if let PluginEvent::Revoked(revocation) = event {
                let released = listening.release_holding(revocation);
                write(&listening, format!("released {released:?}"));
            }
        });
        match context.get(&wanted) {
            Ok(object) => write(
                context,
                format!("holds {wanted} at {}", address_of(&object)),
            ),
            Err(refused) => return finished(Err(format!("{wanted} was not got: {refused}"))),
        }
        finished(Ok(()))
    }
}

/// Waits in its activate, on the thread dispatching the host's core, for a want nothing will settle meanwhile.
#[derive(Default)]
pub struct Waiting;

impl Entry for Waiting {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let settled = context
            .want(PLUGIN_PROBE, WantLimits::unbounded())
            .settlement()
            .wait();
        finished(settled.map(|_| ()).map_err(|refused| refused.to_string()))
    }
}

/// Gets the standard's described mirror and reads its enums and calls it, as an in-process plugin does.
#[derive(Default)]
pub struct Describing;

impl Entry for Describing {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let mirror = match context.get("described-mirror") {
            Ok(mirror) => mirror,
            Err(refused) => return finished(Err(format!("the mirror was not got: {refused}"))),
        };
        let shade = context
            .enums_of(&mirror)
            .and_then(|enums| enums.number("described_shade", "DESCRIBED_SHADE_DARK"));
        write(context, format!("shade {shade:?}"));
        let negated = mirror
            .downcast_ref::<BoundDefinition>()
            .map(|bound| {
                let inputs: Inputs = [("number".to_owned(), Value::I64(5))].into_iter().collect();
                format!(
                    "{:?}",
                    bound
                        .call("negate", &inputs)
                        .map(|answer| format!("{answer:?}"))
                )
            })
            .unwrap_or_else(|| "not bound".to_owned());
        write(context, format!("negated {negated}"));
        finished(Ok(()))
    }
}

weivel_rust::export_entry!(Ending);
weivel_rust::export_entry!(consuming_entry, Consuming);
weivel_rust::export_entry!(panicking_entry, Panicking);
weivel_rust::export_entry!(owning_entry, Owning::default());
weivel_rust::export_entry!(holding_entry, Holding);
weivel_rust::export_entry!(waiting_entry, Waiting);
weivel_rust::export_entry!(describing_entry, Describing);

/// Keeps the described mirror it gets and calls it in its deactivate, which may come after the library's unload.
#[derive(Default)]
pub struct Keeping {
    kept: Mutex<Option<(Context, Object)>>,
}

fn negate_through(mirror: &Object) -> String {
    let Some(bound) = mirror.downcast_ref::<BoundDefinition>() else {
        return "not bound".to_owned();
    };
    let inputs: Inputs = [("number".to_owned(), Value::I64(5))].into_iter().collect();
    format!("{:?}", bound.call("negate", &inputs))
}

impl Entry for Keeping {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        match context.get("described-mirror") {
            Ok(mirror) => {
                *self.kept.lock().unwrap() = Some((context.clone(), mirror));
                finished(Ok(()))
            }
            Err(refused) => finished(Err(refused.to_string())),
        }
    }

    fn deactivate(&self) -> Option<Pending<Finished>> {
        let kept = self.kept.lock().unwrap().take();
        if let Some((context, mirror)) = kept {
            write(&context, format!("answered {}", negate_through(&mirror)));
        }
        Some(finished(Ok(())))
    }
}

/// Finishes its deactivate later, from a thread of its own.
#[derive(Default)]
pub struct LateDeactivating;

impl Entry for LateDeactivating {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        finished(Ok(()))
    }

    fn deactivate(&self) -> Option<Pending<Finished>> {
        let (later, settle) = weivel_rust::context::pending();
        weivel_rust::host::plugin_thread(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            settle.settle(Ok(()));
        })
        .expect("the thread starts");
        Some(later)
    }
}

/// Writes the name of the thread its activate runs on.
#[derive(Default)]
pub struct ThreadNaming;

impl Entry for ThreadNaming {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        write(context, format!("on {:?}", std::thread::current().name()));
        finished(Ok(()))
    }
}

static STASH: Mutex<Option<Object>> = Mutex::new(None);

/// Stashes the described mirror where code of this library outlives its plugin.
#[derive(Default)]
pub struct Stashing;

impl Entry for Stashing {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        match context.get("described-mirror") {
            Ok(mirror) => {
                *STASH.lock().unwrap() = Some(mirror);
                finished(Ok(()))
            }
            Err(refused) => finished(Err(refused.to_string())),
        }
    }
}

/// Calls the stashed mirror, after the plugin that stashed it is gone.
#[derive(Default)]
pub struct StashCalling;

impl Entry for StashCalling {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let Some(mirror) = STASH.lock().unwrap().clone() else {
            return finished(Err("nothing is stashed".to_owned()));
        };
        write(
            context,
            format!("stash answered {}", negate_through(&mirror)),
        );
        finished(Ok(()))
    }
}

/// Opens a cursor through the described walker and keeps it, so the library's unload is what releases it.
#[derive(Default)]
pub struct Cursoring {
    kept: Mutex<Vec<Value>>,
}

impl Entry for Cursoring {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let walker = match context.get("described-walker") {
            Ok(walker) => walker,
            Err(refused) => return finished(Err(refused.to_string())),
        };
        let Some(bound) = walker.downcast_ref::<BoundDefinition>() else {
            return finished(Err("the walker is not bound".to_owned()));
        };
        let inputs: Inputs = [("label".to_owned(), Value::Text(Some("walk".to_owned())))]
            .into_iter()
            .collect();
        match bound.call("open", &inputs) {
            Ok(weivel_rust::host::DescribedAnswer::Answered(answers)) => {
                if let Some(cursor) = answers.value().cloned() {
                    self.kept.lock().unwrap().push(cursor);
                }
                write(context, "opened".to_owned());
                finished(Ok(()))
            }
            other => finished(Err(format!("open answered {other:?}"))),
        }
    }
}

/// The plugin a `host` vector's plugin is: what it does is the vector's own words for it, which the suite writes in
/// the run's directory, found through the run pointer file of this process.
#[derive(Default)]
pub struct HostVectorPlugin {
    run: Mutex<Option<Arc<host_vector::Run>>>,
    registrations: Mutex<Vec<weivel_rust::context::ServiceRegistration>>,
}

impl Entry for HostVectorPlugin {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let run = match host_vector::Run::of(context) {
            Ok(run) => Arc::new(run),
            Err(failure) => return finished(Err(failure)),
        };
        *self.run.lock().unwrap() = Some(run.clone());
        for (id, methods) in run.provided() {
            match context.register(&id, Arc::new(methods)) {
                Ok(registration) => self.registrations.lock().unwrap().push(registration),
                Err(refused) => {
                    return finished(Err(format!("{id} was not registered: {refused}")));
                }
            }
        }
        let (activating, settle) = weivel_rust::context::pending();
        if let Err(error) = weivel_rust::host::plugin_thread(move || settle.settle(run.activate()))
        {
            return finished(Err(format!(
                "the activation's thread did not start: {error}"
            )));
        }
        activating
    }

    fn actions(&self) -> weivel_rust::host::Methods {
        match self.run.lock().unwrap().as_ref() {
            Some(run) => run.actions(),
            None => weivel_rust::host::Methods::new(),
        }
    }

    fn deactivate(&self) -> Option<Pending<Finished>> {
        if let Some(run) = self.run.lock().unwrap().clone() {
            run.stop_relay();
        }
        self.release_subscriptions();
        Some(finished(Ok(())))
    }

    fn forgotten(&self, _: &Context) {
        self.release_subscriptions();
    }
}

impl HostVectorPlugin {
    /// Releases the subscriptions its steps made, before the program forgets its events, so a release never comes
    /// after them; one whose activation failed is never deactivated, so its forgetting does it.
    fn release_subscriptions(&self) {
        let run = self.run.lock().unwrap().clone();
        if let Some(run) = run {
            run.release_subscriptions();
        }
    }
}

weivel_rust::export_entry!(keeping_entry, Keeping::default());
weivel_rust::export_entry!(late_entry, LateDeactivating);
weivel_rust::export_entry!(thread_naming_entry, ThreadNaming);
weivel_rust::export_entry!(stashing_entry, Stashing);
weivel_rust::export_entry!(stash_calling_entry, StashCalling);
weivel_rust::export_entry!(cursoring_entry, Cursoring::default());

static TREE_STASH: Mutex<Option<BoundDefinition>> = Mutex::new(None);
static TREE_CURSORS: Mutex<Vec<Value>> = Mutex::new(Vec::new());

/// Stashes the bound definition its action `stash` is handed in a value tree, so it outlives the call that handed it,
/// and calls it from `call_stashed`, answering what the call answered as text; `open_through_stashed` keeps a cursor
/// the stashed walker opens, and `serve_counter` answers a counter it lays out from methods of its own.
#[derive(Default)]
pub struct TreeStashing;

impl Entry for TreeStashing {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        finished(Ok(()))
    }

    fn actions(&self) -> weivel_rust::host::Methods {
        weivel_rust::host::Methods::new()
            .with("stash", |arguments| match arguments {
                Some(Tree::Definition(TreeDefinition::Bound(bound))) => {
                    *TREE_STASH.lock().unwrap() = Some(bound.clone());
                    Ok(None)
                }
                other => Err(format!("stash was handed {other:?}").into()),
            })
            .with("call_stashed", |_| {
                let stashed = TREE_STASH.lock().unwrap().clone();
                let stashed = stashed.ok_or_else(|| "nothing is stashed".to_owned())?;
                let inputs: Inputs = [("number".to_owned(), Value::I64(5))].into_iter().collect();
                Ok(Some(Tree::Text(format!(
                    "{:?}",
                    stashed.call("negate", &inputs)
                ))))
            })
            .with("open_through_stashed", |_| {
                let stashed = TREE_STASH.lock().unwrap().clone();
                let stashed = stashed.ok_or_else(|| "nothing is stashed".to_owned())?;
                let inputs: Inputs = [("label".to_owned(), Value::Text(Some("walk".to_owned())))]
                    .into_iter()
                    .collect();
                match stashed.call("open", &inputs) {
                    Ok(weivel_rust::host::DescribedAnswer::Answered(answers)) => {
                        TREE_CURSORS
                            .lock()
                            .unwrap()
                            .extend(answers.value().cloned());
                        Ok(None)
                    }
                    other => Err(format!("open answered {other:?}").into()),
                }
            })
            .with("serve_counter", |_| {
                let stashed = TREE_STASH.lock().unwrap().clone();
                let stashed = stashed.ok_or_else(|| "nothing is stashed".to_owned())?;
                let counter = weivel_rust::host::Methods::new()
                    .with("add", |arguments| {
                        let amount = match arguments {
                            Some(Tree::Record(members)) => members
                                .iter()
                                .find_map(|(name, value)| match (name.as_str(), value) {
                                    ("amount", Tree::Number(amount)) => Some(*amount),
                                    _ => None,
                                })
                                .unwrap_or(0.0),
                            _ => 0.0,
                        };
                        Ok(Some(Tree::Record(vec![(
                            "total".to_owned(),
                            Tree::Number(1000.0 + amount),
                        )])))
                    })
                    .with("release_refusal", |_| Ok(None));
                let handed = stashed
                    .serve_nested("described_counter", counter)
                    .map_err(|refused| refused.to_string())?;
                Ok(Some(Tree::Definition(TreeDefinition::Handed(handed))))
            })
            .with("forget_stashed", |_| {
                TREE_STASH.lock().unwrap().take();
                TREE_CURSORS.lock().unwrap().clear();
                Ok(None)
            })
    }
}

weivel_rust::export_entry!(tree_stashing_entry, TreeStashing);
/// Registers a service offering one method by name, `ping`, answering `pong`, when its action `register` runs, a
/// call made outside any activation, so the registration's events are dispatched within that call.
#[derive(Default)]
pub struct MethodsProviding {
    context: Arc<Mutex<Option<Context>>>,
    registration: Arc<Mutex<Option<weivel_rust::context::ServiceRegistration>>>,
}

impl Entry for MethodsProviding {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        *self.context.lock().unwrap() = Some(context.clone());
        finished(Ok(()))
    }

    fn actions(&self) -> weivel_rust::host::Methods {
        let context = self.context.clone();
        let registration = self.registration.clone();
        weivel_rust::host::Methods::new().with("register", move |_| {
            let context = context.lock().unwrap().clone().ok_or("not activated")?;
            let methods = weivel_rust::host::Methods::new().with("ping", |_| {
                Ok(Some(weivel_rust::host::Tree::Text("pong".to_owned())))
            });
            let registered = context
                .register("provider:methods", Arc::new(methods))
                .map_err(|refused| refused.to_string())?;
            *registration.lock().unwrap() = Some(registered);
            Ok(None)
        })
    }
}

/// Gets its config and keeps it, reading `greeting` through it whenever its action `greeting` runs.
#[derive(Default)]
pub struct ConfigKeeping {
    config: Arc<Mutex<Option<Object>>>,
}

impl Entry for ConfigKeeping {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        match context.get("weivel.config") {
            Ok(config) => {
                *self.config.lock().unwrap() = Some(config);
                finished(Ok(()))
            }
            Err(refused) => finished(Err(refused.to_string())),
        }
    }

    fn actions(&self) -> weivel_rust::host::Methods {
        let kept = self.config.clone();
        weivel_rust::host::Methods::new().with("greeting", move |_| {
            let object = kept.lock().unwrap().clone().ok_or("no config is kept")?;
            let config =
                weivel_rust::standard::Config::of(&object).ok_or("the config is not bound")?;
            match config.get("greeting") {
                Ok(setting) => Ok(Some(weivel_rust::host::Tree::Text(format!("{setting:?}")))),
                Err(refused) => Err(refused.into()),
            }
        })
    }
}

/// Reads the enums of the contract published for `described.mirroring` through its context, when its action `shade`
/// runs.
#[derive(Default)]
pub struct ContractEnumsReading {
    context: Arc<Mutex<Option<Context>>>,
}

impl Entry for ContractEnumsReading {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        *self.context.lock().unwrap() = Some(context.clone());
        finished(Ok(()))
    }

    fn actions(&self) -> weivel_rust::host::Methods {
        let context = self.context.clone();
        weivel_rust::host::Methods::new().with("shade", move |_| {
            let context = context.lock().unwrap().clone().ok_or("not activated")?;
            Ok(context
                .capability_enums("described.mirroring")
                .and_then(|enums| enums.number("described_shade", "DESCRIBED_SHADE_DARK"))
                .map(|number| weivel_rust::host::Tree::Number(f64::from(number))))
        })
    }
}

/// Provides the wire probe as a C definition it binds from the probe library `scripts/native` builds beside it.
#[derive(Default)]
pub struct CProbeProviding;

impl Entry for CProbeProviding {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/native")
            .join(format!(
                "{}weivel_standard_wire_probe{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ));
        finished(wire_probe::provide_c_probe(context, &library))
    }
}

/// Provides a listener made in Rust from the probe library's takes description, bound as a C caller sees it.
#[derive(Default)]
pub struct MadeListenerProviding;

impl Entry for MadeListenerProviding {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../build/native")
            .join(format!(
                "{}weivel_standard_wire_probe{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ));
        finished(wire_probe::provide_made_listener(context, &library))
    }
}

weivel_rust::export_entry!(made_listener_entry, MadeListenerProviding);
weivel_rust::export_entry!(contract_enums_entry, ContractEnumsReading::default());
weivel_rust::export_entry!(c_probe_entry, CProbeProviding);
weivel_rust::export_entry!(config_keeping_entry, ConfigKeeping::default());
weivel_rust::export_entry!(methods_entry, MethodsProviding::default());
weivel_rust::export_entry!(host_vector_entry, HostVectorPlugin::default());

mod host_vector;
mod mirror;
mod payload_json;
mod relay;
mod wire_probe;
