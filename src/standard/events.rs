//! The standard's event bus, `event_bus.h`, resolved by name from the standard's binary and declared by hand, and each
//! plugin's `weivel.events` it makes, bound through the standard's own description of `events.h`.

use std::ffi::{CString, c_char, c_int, c_void};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use super::binding::Strings;
use crate::core::{DescribedDefinition, LibraryBinary, LoadFailure};
use crate::host::{
    BoundDefinition, CarriedScope, DescriptionCheck, Holdings, Mapping, bind_described_carried,
};

const STATUS_OK: c_int = 0;

/// `weivel_event_declarations`, declared by hand from the core's `core.h`.
#[repr(C)]
struct EventDeclarations {
    publishes: Strings,
    subscribes: Strings,
}

/// `weivel_standard_event_bus_options`, declared by hand from `event_bus.h`.
#[repr(C)]
pub(crate) struct BusOptions {
    pub(crate) size: u32,
    pub(crate) queue_capacity: u32,
    pub(crate) wake: Option<unsafe extern "C" fn(*mut c_void)>,
    pub(crate) wake_context: *mut c_void,
}

type Create = unsafe extern "C" fn(*const BusOptions, *mut *mut c_void) -> c_int;
type Open = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const EventDeclarations,
    *mut *const c_void,
) -> c_int;
type OnDefinition = unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int;
type Deliver = unsafe extern "C" fn(*mut c_void) -> c_int;
type Destroy = unsafe extern "C" fn(*mut c_void);
type DescriptionSymbol = unsafe extern "C" fn() -> *const c_void;

struct BusFunctions {
    create: Create,
    open: Open,
    close: OnDefinition,
    forget: OnDefinition,
    deliver: Deliver,
    destroy: Destroy,
    description: usize,
    /// Whether the standard's check passed `description`, which nothing is bound through otherwise.
    description_checked: bool,
    binary: Arc<LibraryBinary>,
}

/// A call of the bus that answered neither OK nor anything the binding reads: the call and the `weivel_status` it
/// answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventBusRefused {
    /// The bus's function that answered it.
    pub call: &'static str,
    /// The `weivel_status` it answered.
    pub status: i32,
}

impl fmt::Display for EventBusRefused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} answered status {}", self.call, self.status)
    }
}

impl std::error::Error for EventBusRefused {}

fn answered(call: &'static str, status: c_int) -> Result<(), EventBusRefused> {
    if status == STATUS_OK {
        Ok(())
    } else {
        Err(EventBusRefused { call, status })
    }
}

/// The standard's event bus functions and the description of the events it makes, bound from its shared binary, which
/// stays open while any of them, a bus or a plugin's events lives. Cloning it shares the binding.
#[derive(Clone)]
pub struct StandardEvents {
    functions: Arc<BusFunctions>,
}

impl fmt::Debug for StandardEvents {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("StandardEvents")
    }
}

fn address(binary: &LibraryBinary, name: &'static str) -> Result<usize, LoadFailure> {
    binary
        .symbol_address(name)
        .ok_or(LoadFailure::MissingFunction(name))
}

impl StandardEvents {
    /// Opens the standard's shared binary at `path`, resolves the bus's functions and the events' description, and has
    /// `check` judge that description once; a bus is made only when it passed.
    pub(crate) fn load(
        path: &Path,
        check: &dyn DescriptionCheck,
    ) -> Result<StandardEvents, LoadFailure> {
        let binary = LibraryBinary::open(path, None, Box::new(|| {}))
            .map_err(|_| LoadFailure::NotALibrary)?;
        let description_symbol = address(&binary, "weivel_standard_events_description")?;
        // SAFETY: `descriptions.h` declares the symbol as `const weivel_standard_description *f(void)`, answering a
        // description that lives as long as the binary.
        let description = unsafe {
            std::mem::transmute::<usize, DescriptionSymbol>(description_symbol)() as usize
        };
        let description_checked = check
            .check_alone(&DescribedDefinition::pair(description, 0))
            .is_ok();
        // SAFETY: `event_bus.h` declares each of these symbols as a function of exactly its type.
        let functions = unsafe {
            BusFunctions {
                create: std::mem::transmute::<usize, Create>(address(
                    &binary,
                    "weivel_standard_event_bus_create",
                )?),
                open: std::mem::transmute::<usize, Open>(address(
                    &binary,
                    "weivel_standard_event_bus_open",
                )?),
                close: std::mem::transmute::<usize, OnDefinition>(address(
                    &binary,
                    "weivel_standard_event_bus_close",
                )?),
                forget: std::mem::transmute::<usize, OnDefinition>(address(
                    &binary,
                    "weivel_standard_event_bus_forget",
                )?),
                deliver: std::mem::transmute::<usize, Deliver>(address(
                    &binary,
                    "weivel_standard_event_bus_deliver",
                )?),
                destroy: std::mem::transmute::<usize, Destroy>(address(
                    &binary,
                    "weivel_standard_event_bus_destroy",
                )?),
                description,
                description_checked,
                binary,
            }
        };
        Ok(StandardEvents {
            functions: Arc::new(functions),
        })
    }

    /// The revision of `weivel.events` the standard's bus serves, as its description states it; 0 when none is read.
    pub(crate) fn revision(&self) -> u32 {
        if !self.functions.description_checked {
            return 0;
        }
        // SAFETY: the check passed the description, which lives as long as the binary the functions hold.
        unsafe { crate::host::revision_at(self.functions.description) }
    }

    /// Makes a bus whose subscriptions each hold `queue_capacity` events, 0 meaning the standard's default, and which
    /// calls `wake`, from whichever thread published, when a queue goes from empty to holding an event.
    pub fn bus(
        &self,
        queue_capacity: u32,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<EventBus, EventBusRefused> {
        if !self.functions.description_checked {
            return Err(EventBusRefused {
                call: "weivel_standard_description_check",
                status: crate::core::STATUS_MALFORMED,
            });
        }
        let wake = Box::new(Wake(wake));
        let options = BusOptions {
            size: size_of::<BusOptions>() as u32,
            queue_capacity,
            wake: Some(wake_trampoline),
            wake_context: &*wake as *const Wake as *mut c_void,
        };
        let mut bus: *mut c_void = std::ptr::null_mut();
        // SAFETY: the options are the crate's own for the call, and the wake they name lives as long as the bus.
        let status = unsafe { (self.functions.create)(&options, &mut bus) };
        answered("weivel_standard_event_bus_create", status)?;
        Ok(EventBus {
            functions: self.functions.clone(),
            bus: bus as usize,
            _wake: wake,
        })
    }
}

/// What the bus calls when it wakes its program.
struct Wake(Arc<dyn Fn() + Send + Sync>);

unsafe extern "C" fn wake_trampoline(context: *mut c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: the context is the bus's own `Wake`, which lives as long as the bus that calls it.
        let wake = unsafe { &*(context as *const Wake) };
        (wake.0)();
    }));
}

/// One event bus, `weivel_standard_event_bus`, destroyed when dropped. Its calls may come from any thread, as
/// `event_bus.h` says.
pub struct EventBus {
    functions: Arc<BusFunctions>,
    bus: usize,
    _wake: Box<Wake>,
}

impl fmt::Debug for EventBus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "EventBus({:#x})", self.bus)
    }
}

/// One plugin's `weivel.events`, which the bus made: the address of its definition, and that definition bound through
/// the standard's description, its library the standard's binary, so it crosses the plugin seam as a library's does.
/// It is bound as a carried definition whose scope [`EventBus::forget`] ends first, so a call through it afterwards,
/// a subscription's release among them, is refused on either side of the seam rather than reaching freed memory.
#[derive(Clone)]
pub struct PluginEvents {
    address: usize,
    bound: BoundDefinition,
    carrier: Arc<CarriedScope>,
}

impl fmt::Debug for PluginEvents {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "PluginEvents({:#x})", self.address)
    }
}

impl PluginEvents {
    /// The definition, bound, as a plugin is offered it.
    pub fn definition(&self) -> &BoundDefinition {
        &self.bound
    }
}

fn lent_texts(texts: &[String]) -> Result<Vec<CString>, EventBusRefused> {
    texts
        .iter()
        .map(|text| CString::new(text.as_str()))
        .collect::<Result<_, _>>()
        .map_err(|_| EventBusRefused {
            call: "weivel_standard_event_bus_open",
            status: crate::core::STATUS_MALFORMED,
        })
}

fn strings_of(texts: &[*const c_char]) -> Strings {
    Strings {
        items: texts.as_ptr(),
        count: texts.len() as u32,
    }
}

impl EventBus {
    /// Makes one plugin's events: every event it publishes carries `publisher`, and it publishes on the topics of
    /// `publishes` and subscribes to those of `subscribes` alone.
    pub fn open(
        &self,
        publisher: &str,
        publishes: &[String],
        subscribes: &[String],
    ) -> Result<PluginEvents, EventBusRefused> {
        let publisher = CString::new(publisher).map_err(|_| EventBusRefused {
            call: "weivel_standard_event_bus_open",
            status: crate::core::STATUS_MALFORMED,
        })?;
        let published = lent_texts(publishes)?;
        let subscribed = lent_texts(subscribes)?;
        let published_pointers: Vec<*const c_char> =
            published.iter().map(|text| text.as_ptr()).collect();
        let subscribed_pointers: Vec<*const c_char> =
            subscribed.iter().map(|text| text.as_ptr()).collect();
        let declarations = EventDeclarations {
            publishes: strings_of(&published_pointers),
            subscribes: strings_of(&subscribed_pointers),
        };
        let mut definition: *const c_void = std::ptr::null();
        // SAFETY: every text and list lives for the call, which copies them, and the bus is this one's own.
        let status = unsafe {
            (self.functions.open)(
                self.bus as *mut c_void,
                publisher.as_ptr(),
                &declarations,
                &mut definition,
            )
        };
        answered("weivel_standard_event_bus_open", status)?;
        let address = definition as usize;
        let described = DescribedDefinition::pair(self.functions.description, address);
        let mapping = Mapping::Library(Arc::downgrade(&self.functions.binary));
        match bind_described_carried(&described, mapping, &Holdings::of_a_library()) {
            Ok((bound, carrier)) => Ok(PluginEvents {
                address,
                bound,
                carrier,
            }),
            Err(_) => {
                // SAFETY: the definition is one this bus made and nothing else holds.
                unsafe { (self.functions.forget)(self.bus as *mut c_void, definition) };
                Err(EventBusRefused {
                    call: "weivel_standard_events_description",
                    status: crate::core::STATUS_MALFORMED,
                })
            }
        }
    }

    /// Closes a plugin's events: its subscriptions hear nothing more, and its publishes and subscribes are refused.
    pub fn close(&self, events: &PluginEvents) -> Result<(), EventBusRefused> {
        // SAFETY: the definition is one this bus made and has not forgotten, as `forget` takes it by value.
        let status =
            unsafe { (self.functions.close)(self.bus as *mut c_void, events.address as *const _) };
        answered("weivel_standard_event_bus_close", status)
    }

    /// Frees what is left of a plugin's events, once its plugin can no longer call them: first every call through them
    /// is refused from then on, the calls still running are waited for, and every subscription got through them on
    /// this side of the seam is released.
    pub fn forget(&self, events: PluginEvents) -> Result<(), EventBusRefused> {
        let (ended, idle) = std::sync::mpsc::channel();
        events.carrier.end(Box::new(move || {
            let _ = ended.send(());
        }));
        let _ = idle.recv();
        // SAFETY: as for `close`; the events are taken, so they are forgotten once.
        let status =
            unsafe { (self.functions.forget)(self.bus as *mut c_void, events.address as *const _) };
        answered("weivel_standard_event_bus_forget", status)
    }

    /// Delivers, on the calling thread, every event queued when the call began.
    pub fn deliver(&self) -> Result<(), EventBusRefused> {
        // SAFETY: the bus is this one's own.
        let status = unsafe { (self.functions.deliver)(self.bus as *mut c_void) };
        answered("weivel_standard_event_bus_deliver", status)
    }
}

impl Drop for EventBus {
    fn drop(&mut self) {
        // SAFETY: the bus is this one's own, destroyed once, here.
        unsafe { (self.functions.destroy)(self.bus as *mut c_void) };
    }
}
