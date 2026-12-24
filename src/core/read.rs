//! Reading what the core hands out into the crate's own values, before the struct carrying it is released.

use std::ffi::{CStr, c_char};

use super::abi;
use super::codes::RefusalCode;
use super::values::{
    ContractRevision, Handle, Manifest, Number, Refusal, ServiceOffer, ServiceWant, Shortfall,
};

/// The text an event carries in place of one the core handed out that is not UTF-8.
pub(crate) const UNREADABLE_TEXT: &str =
    "the core handed out a text that is not UTF-8, so it is left out";

/// Reads texts and lists out of the core's memory, remembering whether anything had to be left out.
#[derive(Default)]
pub(crate) struct Reader {
    pub(crate) incomplete: bool,
}

impl Reader {
    /// The text at `pointer`, empty for NULL.
    ///
    /// # Safety
    /// `pointer` is NULL or a NUL-terminated string the core keeps alive for the call.
    pub(crate) unsafe fn text(&mut self, pointer: *const c_char) -> String {
        // SAFETY: as the caller promises.
        unsafe { self.optional_text(pointer) }.unwrap_or_default()
    }

    /// The text at `pointer`, `None` for NULL.
    ///
    /// # Safety
    /// As for [`Reader::text`].
    pub(crate) unsafe fn optional_text(&mut self, pointer: *const c_char) -> Option<String> {
        if pointer.is_null() {
            return None;
        }
        // SAFETY: as the caller promises.
        let bytes = unsafe { CStr::from_ptr(pointer) }.to_bytes();
        match std::str::from_utf8(bytes) {
            Ok(text) => Some(text.to_owned()),
            Err(_) => {
                self.incomplete = true;
                Some(UNREADABLE_TEXT.to_owned())
            }
        }
    }

    /// Every text of a list.
    ///
    /// # Safety
    /// `strings.items` holds `strings.count` valid texts, or is NULL with a count of 0.
    pub(crate) unsafe fn strings(&mut self, strings: abi::Strings) -> Vec<String> {
        // SAFETY: as the caller promises.
        let items = unsafe { slice(strings.items, strings.count) };
        // SAFETY: each item is a text the core keeps alive, as the caller promises.
        items
            .iter()
            .map(|item| unsafe { self.text(*item) })
            .collect()
    }

    /// Every number of a list, stepped through at the stride its first element declares.
    ///
    /// # Safety
    /// `numbers.items` holds `numbers.count` elements of the stride the first declares, or is NULL with a count of 0.
    pub(crate) unsafe fn numbers(&mut self, numbers: abi::Numbers) -> Vec<Number> {
        // SAFETY: as the caller promises.
        let elements: Vec<abi::Number> = unsafe { strided(numbers.items, numbers.count) };
        elements
            .into_iter()
            // SAFETY: each name is a text the core keeps alive, as the caller promises.
            .map(|number| Number {
                name: unsafe { self.text(number.name) },
                value: number.value,
            })
            .collect()
    }

    /// # Safety
    /// `items` is an array of `count` shortfalls the core answered, or NULL for none.
    pub(crate) unsafe fn shortfalls(
        &mut self,
        items: *const abi::Shortfall,
        count: u32,
    ) -> Vec<Shortfall> {
        // SAFETY: as the caller promises.
        unsafe {
            strided(items, count)
                .into_iter()
                .map(|shortfall| Shortfall {
                    id: self.text(shortfall.id),
                    built_with: shortfall.built_with,
                    offered: shortfall.offered,
                })
                .collect()
        }
    }

    /// A refusal with what it is about.
    ///
    /// # Safety
    /// The refusal's texts and `subject` are NULL or texts the core keeps alive.
    pub(crate) unsafe fn refusal(
        &mut self,
        refusal: abi::Refusal,
        subject: *const c_char,
        has_fix: u32,
    ) -> Refusal {
        Refusal {
            code: RefusalCode(refusal.code),
            // SAFETY: as the caller promises, for each of the three texts.
            detail: unsafe { self.text(refusal.detail) },
            fix: unsafe { self.text(refusal.fix) },
            subject: unsafe { self.optional_text(subject) },
            has_fix: has_fix != 0,
        }
    }
}

/// The handles of a list.
///
/// # Safety
/// `items` holds `count` handles, or is NULL with a count of 0.
pub(crate) unsafe fn handles(items: *const u64, count: u32) -> Vec<Handle> {
    // SAFETY: as the caller promises.
    unsafe { slice(items, count) }
        .iter()
        .map(|handle| Handle(*handle))
        .collect()
}

/// The elements of an array that never grows, at the crate's own stride.
///
/// # Safety
/// `items` holds `count` elements of `T`, or is NULL with a count of 0.
pub(crate) unsafe fn slice<'a, T>(items: *const T, count: u32) -> &'a [T] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: as the caller promises.
    unsafe { std::slice::from_raw_parts(items, count as usize) }
}

/// The elements of an array that may grow, each beginning with its `uint32_t size`, stepped through at the stride the
/// first declares. Only the bytes both the core and the crate know are read; a field the core's elements lack keeps
/// its zero default.
///
/// # Safety
/// `items` holds `count` elements of the stride the first declares, or is NULL with a count of 0.
pub(crate) unsafe fn strided<T: abi::SizePrefixed>(items: *const T, count: u32) -> Vec<T> {
    if items.is_null() || count == 0 {
        return Vec::new();
    }
    // SAFETY: the array is not empty, as the caller promises, and `T` begins with its size.
    let stride = unsafe { items.cast::<u32>().read_unaligned() } as usize;
    let known = stride.min(std::mem::size_of::<T>());
    (0..count as usize)
        .map(|index| {
            let mut element = abi::answer_struct::<T>();
            // SAFETY: element `index` lies `index * stride` bytes in and spans at least `known` bytes.
            unsafe {
                let source = items.cast::<u8>().add(index * stride);
                std::ptr::copy_nonoverlapping(source, (&raw mut element).cast::<u8>(), known);
            }
            element
        })
        .collect()
}

/// One list of the events `manifest` declares, none for a manifest whose `size` stops before them.
///
/// # Safety
/// As for [`manifest_at`].
unsafe fn events_of(
    manifest: &abi::Manifest,
    list: impl Fn(&abi::EventDeclarations) -> abi::Strings,
    reader: &mut Reader,
) -> Vec<String> {
    let carries_events = manifest.size as usize
        >= std::mem::offset_of!(abi::Manifest, events)
            + std::mem::size_of::<abi::EventDeclarations>();
    if !carries_events {
        return Vec::new();
    }
    // SAFETY: the manifest's size covers its events, as the caller promises of every list it points at.
    unsafe { reader.strings(list(&manifest.events)) }
}

/// The contracts `manifest` names, none for a manifest whose `size` stops before them.
///
/// # Safety
/// As for [`manifest_at`].
unsafe fn contracts_of(manifest: &abi::Manifest, reader: &mut Reader) -> Vec<ContractRevision> {
    let carries_contracts = manifest.size as usize
        >= std::mem::offset_of!(abi::Manifest, contracts) + std::mem::size_of::<abi::Contracts>();
    if !carries_contracts {
        return Vec::new();
    }
    // SAFETY: the manifest's size covers its contracts, as the caller promises of every list it points at.
    unsafe {
        strided(manifest.contracts.items, manifest.contracts.count)
            .into_iter()
            .map(|contract| ContractRevision {
                id: reader.text(contract.id),
                revision: contract.revision,
            })
            .collect()
    }
}

fn choice_of(choice: u32) -> Option<bool> {
    match choice {
        abi::CHOICE_NO => Some(false),
        abi::CHOICE_YES => Some(true),
        _ => None,
    }
}

/// Reads the core's `weivel_manifest` at `manifest` into the crate's [`Manifest`], as a reader of manifests other than
/// the crate's own, the standard's among them, hands it one.
///
/// # Safety
/// `manifest` is a `weivel_manifest` of the core's layout whose texts and lists live for the call.
pub(crate) unsafe fn manifest_at(manifest: *const std::ffi::c_void) -> Manifest {
    let mut reader = Reader::default();
    // SAFETY: as the caller promises.
    let manifest = unsafe { &*(manifest as *const abi::Manifest) };
    // SAFETY: as the caller promises, for every text and list the manifest points at.
    unsafe {
        Manifest {
            import_name: reader.text(manifest.import_name),
            entry: reader.optional_text(manifest.entry),
            targets: reader.strings(manifest.targets),
            capabilities_provided: reader.strings(manifest.capabilities.provides),
            capabilities_consumed: reader.strings(manifest.capabilities.consumes),
            services_provided: strided(
                manifest.services.provides.items,
                manifest.services.provides.count,
            )
            .into_iter()
            .map(|offer| ServiceOffer {
                id: reader.text(offer.id),
                attributes: reader.numbers(offer.attributes),
            })
            .collect(),
            services_consumed: strided(
                manifest.services.consumes.items,
                manifest.services.consumes.count,
            )
            .into_iter()
            .map(|want| ServiceWant {
                id: reader.text(want.id),
                provider: reader.optional_text(want.provider),
                optional: choice_of(want.optional),
                degradable: choice_of(want.degradable),
                constraints: reader.numbers(want.constraints),
            })
            .collect(),
            permissions: reader.strings(manifest.permissions),
            identity: reader.optional_text(manifest.identity),
            events_published: events_of(manifest, |events| events.publishes, &mut reader),
            events_subscribed: events_of(manifest, |events| events.subscribes, &mut reader),
            contracts: contracts_of(manifest, &mut reader),
        }
    }
}
