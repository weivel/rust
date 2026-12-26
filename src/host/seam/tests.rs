//! The seam's tables held to their sizes both ways, texts and refusals crossing whole, and what the host keeps of the
//! seam let go of at its end.

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::abi::{
    ANSWERED_FIRST_SHAPE, Answering, CONTEXT_FIRST_SHAPE, ENTRY_FIRST_SHAPE, SeamAnswered,
    SeamCompletion, SeamContext, SeamEntry, SeamText, lend_answered, read_answered,
};
use super::host_side::{crossings_out, entry_of_table, entry_table_of};
use super::seam_entry;
use crate::context::{Context, Pending};
use crate::core::{
    Answer, CoreBinary, EdgeSource, Handle, Manifest, Refusal, RefusalCode, RefusalStatus,
};
use crate::host::{
    Entry, Finished, Host, HostOptions, HostScheduler, MethodFailure, MethodResult, Methods, Tree,
    TreeDefinition,
};

/// Reads back what `answered` lends, as the other side of the seam would.
fn crossed(answered: Result<Answering, Answer>) -> Result<Answering, Answer> {
    let mut read = None;
    // SAFETY: the answer is lent for the call that reads it.
    lend_answered(&answered, |lent| {
        read = Some(unsafe { read_answered(lent) })
    });
    read.expect("an answer is always lent")
}

/// Lends `answered`, cut to `size`, and reads it back.
fn crossed_at_size(answered: Result<Answering, Answer>, size: u32) -> Result<Answering, Answer> {
    let mut read = None;
    lend_answered(&answered, |lent| {
        // SAFETY: the copy is read only up to the `size` it is cut to, and everything it lends lives for the call.
        let mut cut = unsafe { std::ptr::read(lent) };
        cut.size = size;
        // SAFETY: as above.
        read = Some(unsafe { read_answered(&cut) });
    });
    read.expect("an answer is always lent")
}

#[test]
fn a_refusal_crosses_whole_with_texts_past_any_fixed_length() {
    let refusal = Refusal {
        code: RefusalCode::NAME_TAKEN,
        detail: "d".repeat(5000),
        fix: "f".repeat(700),
        subject: Some("s".repeat(600)),
        has_fix: true,
    };
    let refused = Answer::Refused {
        status: RefusalStatus::Refused,
        refusal: Some(refusal),
    };
    assert_eq!(crossed(Err(refused.clone())).err(), Some(refused));
    let mistake = Answer::Mistake("m".repeat(3000));
    assert_eq!(crossed(Err(mistake.clone())).err(), Some(mistake));
}

#[test]
fn an_answer_with_its_lists_crosses_whole() {
    let answered = crossed(Ok(Answering {
        number: 7,
        texts: vec!["a".to_owned(), "b".repeat(900)],
        addresses: vec![1, 2, 3],
        description: 0,
        descriptions: Vec::new(),
        mapping: 0,
        mappings: Vec::new(),
        bytes: vec![0, 1, 255],
    }))
    .expect("success crosses as success");
    assert_eq!(answered.number, 7);
    assert_eq!(answered.texts, vec!["a".to_owned(), "b".repeat(900)]);
    assert_eq!(answered.addresses, vec![1, 2, 3]);
    assert_eq!(answered.bytes, vec![0, 1, 255]);
}

#[test]
fn an_answer_below_its_first_shape_is_a_defect_and_never_reads_as_success() {
    let short = crossed_at_size(Err(Answer::Absent), (ANSWERED_FIRST_SHAPE - 1) as u32);
    assert!(matches!(short, Err(Answer::Defect(_))), "{:?}", short.err());
    let first_shape_only = crossed_at_size(
        Err(Answer::Mistake("cut".to_owned())),
        ANSWERED_FIRST_SHAPE as u32,
    );
    assert_eq!(first_shape_only.err(), Some(Answer::Mistake(String::new())));
    let longer = crossed_at_size(
        Err(Answer::Mistake("whole".to_owned())),
        size_of::<SeamAnswered>() as u32 + 64,
    );
    assert_eq!(longer.err(), Some(Answer::Mistake("whole".to_owned())));
}

struct Settles;

impl Entry for Settles {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        Pending::settled(Ok(()))
    }
}

fn plugin_entry_table() -> SeamEntry {
    let table = seam_entry(|| Arc::new(Settles));
    // SAFETY: `seam_entry` answers a whole table, freed below by its own `free`.
    unsafe { std::ptr::read(table) }
}

#[test]
fn an_entry_table_is_refused_below_its_first_shape_and_taken_longer() {
    let table = plugin_entry_table();
    let mut short = table;
    short.size = (ENTRY_FIRST_SHAPE - 1) as u32;
    assert!(matches!(
        entry_table_of(&short, "short"),
        Err(Answer::Mistake(_))
    ));
    let mut longer = table;
    longer.size = size_of::<SeamEntry>() as u32 + 32;
    assert!(entry_table_of(&longer, "longer").is_ok());
    // SAFETY: the table is the one `seam_entry` made, freed once.
    unsafe { (table.free)(table.data) };
}

#[test]
fn an_entry_table_of_its_first_shape_is_taken_with_no_calls_of_methods() {
    let table = plugin_entry_table();
    assert!(table.action_names.is_some() && table.call.is_some());
    let mut first_shape = table;
    first_shape.size = ENTRY_FIRST_SHAPE as u32;
    let taken = entry_table_of(&first_shape, "first shape").expect("the first shape is taken");
    assert!(taken.action_names.is_none() && taken.call.is_none());
    // SAFETY: the table is the one `seam_entry` made, freed once.
    unsafe { (table.free)(table.data) };
}

#[test]
fn a_size_ending_inside_an_appended_field_takes_none_of_that_field() {
    let table = plugin_entry_table();
    let mut torn = table;
    torn.size = (ENTRY_FIRST_SHAPE + 3) as u32;
    let taken = entry_table_of(&torn, "torn").expect("the first shape is taken");
    assert!(taken.action_names.is_none() && taken.call.is_none());
    // SAFETY: the table is the one `seam_entry` made, freed once.
    unsafe { (table.free)(table.data) };
}

#[test]
fn a_contract_mismatch_crosses_whole() {
    let mismatch = Answer::ContractMismatch {
        capability: "stub-host.tally".to_owned(),
        operation: "count".to_owned(),
    };
    assert_eq!(crossed(Err(mismatch.clone())).err(), Some(mismatch));
}

#[test]
fn a_methods_answer_its_nothing_and_its_failure_cross_as_they_ended() {
    use super::trees::{NoDefinitions, answering_of, result_of};
    use crate::host::Tree;
    let tree = Tree::Record(vec![("user".to_owned(), Tree::Text("someone".to_owned()))]);
    for ended in [
        Ok(Some(tree)),
        Ok(None),
        Err("it threw".into()),
        Err(MethodFailure::OutcomeUnknown("its call broke".to_owned())),
    ] {
        let read = result_of(
            crossed(answering_of(Some(ended.clone()), &NoDefinitions)),
            "login",
            &NoDefinitions,
        );
        assert_eq!(read, ended);
    }
    let not_offered = result_of(
        crossed(answering_of(None, &NoDefinitions)),
        "login",
        &NoDefinitions,
    );
    assert!(
        not_offered.is_err_and(|failure| failure == "the plugin offers no method login".into())
    );
}

#[test]
fn an_answer_of_a_method_that_ran_and_cannot_cross_is_an_unknown_outcome() {
    use super::trees::{NoDefinitions, answering_of, result_of};
    use crate::host::Tree;
    let unwritable = Tree::Definition(TreeDefinition::Methods(Arc::new(Methods::new())));
    let unreadable = Answering {
        number: 1,
        bytes: vec![u8::MAX],
        ..Answering::default()
    };
    for answered in [
        answering_of(Some(Ok(Some(unwritable))), &NoDefinitions),
        Ok(unreadable),
        Err(Answer::Defect("the other side answered nothing".to_owned())),
    ] {
        let read = result_of(crossed(answered), "login", &NoDefinitions);
        assert!(
            matches!(read, Err(MethodFailure::OutcomeUnknown(_))),
            "{read:?}"
        );
    }
}

static FINISHED: Mutex<Vec<(u32, String)>> = Mutex::new(Vec::new());

unsafe extern "C" fn record_finish(_: u64, failed: u32, text: SeamText) {
    // SAFETY: the text is lent for the call.
    FINISHED
        .lock()
        .unwrap()
        .push((failed, unsafe { text.read() }));
}

fn host_context_table(size: u32) -> SeamContext {
    unsafe extern "C" fn write(_: u64, _: u32, _: SeamText) {}
    unsafe extern "C" fn get(_: u64, _: SeamText, _: *const super::abi::SeamAnswer) {}
    unsafe extern "C" fn listed(_: u64, _: *const super::abi::SeamAnswer) {}
    unsafe extern "C" fn want(
        _: u64,
        _: SeamText,
        _: *const super::abi::SeamWantLimits,
        _: u64,
        _: *const super::abi::SeamAnswer,
    ) {
    }
    unsafe extern "C" fn by_handle(_: u64, _: u64, _: *const super::abi::SeamAnswer) {}
    unsafe extern "C" fn watch(
        _: u64,
        _: SeamText,
        _: u32,
        _: u64,
        _: *const super::abi::SeamAnswer,
    ) {
    }
    unsafe extern "C" fn register(
        _: u64,
        _: SeamText,
        _: usize,
        _: u32,
        _: u64,
        _: *const super::abi::SeamAnswer,
    ) {
    }
    unsafe extern "C" fn provide(_: u64, _: SeamText, _: usize, _: *const super::abi::SeamAnswer) {}
    unsafe extern "C" fn dispatches_here(_: u64) -> u32 {
        0
    }
    unsafe extern "C" fn hold(_: u64, _: u64) -> u32 {
        0
    }
    unsafe extern "C" fn unhold(_: u64, _: u64) {}
    SeamContext {
        size,
        data: 1,
        plugin: 1,
        write,
        report: write,
        get,
        ids: listed,
        want,
        withdraw: by_handle,
        watch,
        stop_watch: by_handle,
        register,
        unregister: by_handle,
        release_holding: by_handle,
        provide,
        implementations: get,
        dispatches_here,
        hold: Some(hold),
        unhold: Some(unhold),
        offer_methods: None,
        capability_enums: None,
        closures_make: None,
        closures_release: None,
        calls_make: None,
        calls_invoke: None,
        calls_release: None,
        offer_definition: None,
    }
}

#[test]
fn a_context_table_is_refused_below_its_first_shape_and_taken_longer() {
    let manifest = Manifest {
        import_name: "skewed".to_owned(),
        ..Manifest::default()
    };
    let lent = super::abi::LentManifest::of(&manifest);
    let completion = SeamCompletion {
        size: size_of::<SeamCompletion>() as u32,
        data: 1,
        finish: record_finish,
    };
    for (size, failed) in [
        ((CONTEXT_FIRST_SHAPE - 1) as u32, 1),
        (size_of::<SeamContext>() as u32 + 64, 0),
    ] {
        let table = plugin_entry_table();
        FINISHED.lock().unwrap().clear();
        let context = host_context_table(size);
        // SAFETY: every table lives for the call.
        let taken = unsafe { (table.activate)(table.data, &context, &lent.table(), &completion) };
        assert_eq!(taken, 0);
        let finished = FINISHED.lock().unwrap().clone();
        assert_eq!(finished[0].0, failed, "{finished:?}");
        // SAFETY: as above.
        unsafe { (table.free)(table.data) };
    }
}

fn core_binary() -> CoreBinary {
    let library = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("native")
        .join(format!("{DLL_PREFIX}weivel_core{DLL_SUFFIX}"));
    CoreBinary::load(&library).expect("the pinned core loads: run `cargo run -p native` first")
}

#[test]
fn what_the_host_keeps_of_a_plugin_across_the_seam_is_let_go_of_at_its_forget() {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("native")
        .join(format!("{DLL_PREFIX}weivel_test_plugins{DLL_SUFFIX}"));
    let host = Host::create(
        &core_binary(),
        HostOptions {
            scheduler: HostScheduler::NoClock,
            ..HostOptions::default()
        },
    )
    .unwrap();
    let mut plugins_registered: Vec<Handle> = Vec::new();
    for (name, symbol) in [("owner", "owning_entry"), ("panicking", "panicking_entry")] {
        let entry = host
            .load_entry(&plugins, Some(symbol))
            .expect("the plugin loads");
        let provides: &[&str] = if name == "owner" {
            &["owner:feed"]
        } else {
            &[]
        };
        let manifest = Manifest {
            import_name: name.to_owned(),
            services_provided: provides
                .iter()
                .map(|id| crate::core::ServiceOffer {
                    id: (*id).to_owned(),
                    attributes: Vec::new(),
                })
                .collect(),
            ..Manifest::default()
        };
        plugins_registered.push(host.register(manifest, entry).unwrap());
    }
    let activation = host
        .activate(&plugins_registered, EdgeSource::SERVICES)
        .unwrap();
    activation
        .outcomes
        .iter()
        .for_each(|outcome| drop(outcome.wait()));
    assert_eq!(host.shared.seam.kept_counts().0, 2);
    host.destroy().wait();
    assert_eq!(host.shared.seam.kept_counts(), (0, 0));
}

#[test]
fn what_the_host_keeps_of_the_seam_goes_with_a_host_dropped_without_its_destroy() {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("native")
        .join(format!("{DLL_PREFIX}weivel_test_plugins{DLL_SUFFIX}"));
    let host = Host::create(
        &core_binary(),
        HostOptions {
            scheduler: HostScheduler::NoClock,
            ..HostOptions::default()
        },
    )
    .unwrap();
    let entry = host
        .load_entry(&plugins, Some("owning_entry"))
        .expect("the plugin loads");
    let manifest = Manifest {
        import_name: "owner".to_owned(),
        services_provided: vec![crate::core::ServiceOffer {
            id: "owner:feed".to_owned(),
            attributes: Vec::new(),
        }],
        ..Manifest::default()
    };
    let plugin = host.register(manifest, entry).unwrap();
    let activation = host.activate(&[plugin], EdgeSource::SERVICES).unwrap();
    drop(activation.outcomes[0].wait());
    let registry = Arc::downgrade(&host.shared.seam);
    assert_eq!(host.shared.seam.kept_counts().0, 1);
    drop(activation);
    drop(host);
    assert!(
        registry.upgrade().is_none(),
        "the dropped host's seam registry is still kept"
    );
}

#[derive(Default)]
struct Listens {
    heard: Arc<Mutex<usize>>,
}

impl Entry for Listens {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let heard = self.heard.clone();
        context.listen(move |_| *heard.lock().unwrap() += 1);
        Pending::settled(Ok(()))
    }
}

#[test]
fn an_event_is_ignored_below_its_first_shape_and_heard_longer() {
    let listens = Arc::new(Listens::default());
    let heard = listens.heard.clone();
    let table = seam_entry(move || listens);
    // SAFETY: `seam_entry` answers a whole table, freed below by its own `free`.
    let table = unsafe { std::ptr::read(table) };
    let manifest = Manifest::default();
    let lent = super::abi::LentManifest::of(&manifest);
    let completion = SeamCompletion {
        size: size_of::<SeamCompletion>() as u32,
        data: 1,
        finish: record_finish,
    };
    let context = host_context_table(size_of::<SeamContext>() as u32);
    // SAFETY: every table lives for the call.
    unsafe { (table.activate)(table.data, &context, &lent.table(), &completion) };
    let id = String::new();
    for size in [
        (super::abi::EVENT_FIRST_SHAPE - 1) as u32,
        size_of::<super::abi::SeamEvent>() as u32 + 16,
    ] {
        let event = super::abi::SeamEvent {
            size,
            kind: super::abi::EVENT_REVOKED,
            context: context.data,
            token: 0,
            address: 8,
            registration: 3,
            awaits_release: 0,
            reach_kind: 0,
            id: SeamText::of(&id),
            refusal: super::abi::lend_refusal(None),
            settlement: std::ptr::null(),
            description: 0,
            mapping: 0,
        };
        // SAFETY: the event lives for the call.
        unsafe { (table.hear)(table.data, &event) };
    }
    assert_eq!(*heard.lock().unwrap(), 1);
    // SAFETY: the table is the one `seam_entry` made, freed once.
    unsafe { (table.free)(table.data) };
}

/// Records the plugin of every context that heard an event.
#[derive(Default)]
struct RecordsWhoHeard {
    heard: Arc<Mutex<Vec<u64>>>,
}

impl Entry for RecordsWhoHeard {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let heard = self.heard.clone();
        let plugin = context.plugin().0;
        context.listen(move |_| heard.lock().unwrap().push(plugin));
        Pending::settled(Ok(()))
    }
}

#[test]
fn an_event_reaches_the_context_it_names_of_an_entry_activated_for_two_plugins() {
    let entry = Arc::new(RecordsWhoHeard::default());
    let heard = entry.heard.clone();
    let table = seam_entry(move || entry);
    // SAFETY: `seam_entry` answers a whole table, freed below by its own `free`.
    let table = unsafe { std::ptr::read(table) };
    let manifest = Manifest::default();
    let lent = super::abi::LentManifest::of(&manifest);
    let completion = SeamCompletion {
        size: size_of::<SeamCompletion>() as u32,
        data: 1,
        finish: record_finish,
    };
    let mut first = host_context_table(size_of::<SeamContext>() as u32);
    first.data = 11;
    first.plugin = 101;
    let mut second = first;
    second.data = 22;
    second.plugin = 202;
    for context in [&first, &second] {
        // SAFETY: every table lives for the call.
        unsafe { (table.activate)(table.data, context, &lent.table(), &completion) };
    }
    let id = String::new();
    let event = super::abi::SeamEvent {
        size: size_of::<super::abi::SeamEvent>() as u32,
        kind: super::abi::EVENT_REVOKED,
        context: second.data,
        token: 0,
        address: 8,
        registration: 3,
        awaits_release: 0,
        reach_kind: 0,
        id: SeamText::of(&id),
        refusal: super::abi::lend_refusal(None),
        settlement: std::ptr::null(),
        description: 0,
        mapping: 0,
    };
    // SAFETY: the event lives for the call.
    unsafe { (table.hear)(table.data, &event) };
    assert_eq!(*heard.lock().unwrap(), vec![202]);
    // SAFETY: the table is the one `seam_entry` made, freed once.
    unsafe { (table.free)(table.data) };
}

#[test]
fn a_call_handed_no_answer_is_not_made_and_crashes_nothing() {
    // SAFETY: every argument lives for the call; the answer is NULL on purpose.
    unsafe { super::host_side::call_get_without_an_answer() };
}

#[test]
fn the_methods_a_plugin_offers_are_kept_no_longer_than_the_registration_they_were_said_for() {
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("native")
        .join(format!("{DLL_PREFIX}weivel_test_plugins{DLL_SUFFIX}"));
    let host = Host::create(
        &core_binary(),
        HostOptions {
            scheduler: HostScheduler::NoClock,
            ..HostOptions::default()
        },
    )
    .unwrap();
    let entry = host
        .load_entry(&plugins, Some("methods_entry"))
        .expect("the plugin loads");
    let manifest = Manifest {
        import_name: "provider".to_owned(),
        services_provided: vec![crate::core::ServiceOffer {
            id: "provider:methods".to_owned(),
            attributes: Vec::new(),
        }],
        ..Manifest::default()
    };
    let plugin = host.register(manifest, entry.clone()).unwrap();
    let activation = host.activate(&[plugin], EdgeSource::SERVICES).unwrap();
    drop(activation.outcomes[0].wait());
    assert_eq!(entry.actions().call("register", None), Some(Ok(None)));
    assert_eq!(host.shared.seam.offered_method_count(), 0);
    host.destroy().wait();
}

/// The declaration of the standard's described library, as the standard at `standard` reads it.
fn described_declaration(standard: &Path) -> crate::host::LibraryDeclaration {
    let json = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("siblings/standard/test/described/library.json"),
    )
    .expect("the declaration reads");
    crate::standard::Standard::load(standard)
        .expect("the standard loads")
        .read_library(&json)
        .expect("the declaration is one the standard takes")
}

#[test]
fn a_hold_made_through_a_context_is_let_go_of_after_the_host_let_go_of_that_context() {
    let native = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("native");
    let library = |name: &str| native.join(format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"));
    let reader = crate::standard::StandardContractsReader::load(library("weivel_standard"))
        .expect("the standard's reader loads");
    let host = Host::create(
        &core_binary(),
        HostOptions {
            scheduler: HostScheduler::NoClock,
            contracts_reader: Some(Arc::new(reader)),
            ..HostOptions::default()
        },
    )
    .unwrap();
    let declaration = described_declaration(&library("weivel_standard"));
    let _loaded = host
        .load_library(&library("weivel_standard_described"), &declaration)
        .expect("the described library loads");
    let entry = host
        .load_entry(&library("weivel_test_plugins"), Some("methods_entry"))
        .expect("the plugin loads");
    let manifest = Manifest {
        import_name: "holder".to_owned(),
        services_consumed: vec![crate::core::ServiceWant {
            id: "described-mirror".to_owned(),
            provider: None,
            optional: Some(true),
            degradable: None,
            constraints: Vec::new(),
        }],
        ..Manifest::default()
    };
    let plugin = host.register(manifest, entry).unwrap();
    let activation = host.activate(&[plugin], EdgeSource::SERVICES).unwrap();
    drop(activation.outcomes[0].wait());
    let registry = host.shared.seam.clone();
    let context = registry.context_ids()[0];
    let mapping = super::host_side::get_and_hold(context, "described-mirror");
    assert_eq!(registry.hold_count(mapping), 1);
    assert_eq!(host.release(plugin).wait(), Ok(true));
    assert!(registry.context_ids().is_empty());
    super::host_side::unhold(context, mapping);
    assert_eq!(registry.hold_count(mapping), 0);
    host.destroy().wait();
}

static LATE_THREAD_ENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Finishes its deactivate from a thread of its own, which runs on in the plugin's code after the finish.
struct FinishesLate;

impl Entry for FinishesLate {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        Pending::settled(Ok(()))
    }

    fn deactivate(&self) -> Option<Pending<Finished>> {
        let (later, settle) = crate::context::pending();
        crate::host::plugin_thread(move || {
            settle.settle(Ok(()));
            std::thread::sleep(std::time::Duration::from_millis(100));
            LATE_THREAD_ENDED.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .expect("the thread starts");
        Some(later)
    }
}

#[test]
fn an_entrys_free_returns_only_after_the_thread_that_finished_its_deactivate_has_ended() {
    let table = seam_entry(|| Arc::new(FinishesLate));
    // SAFETY: `seam_entry` answers a whole table, freed below by its own `free`.
    let table = unsafe { std::ptr::read(table) };
    let completion = SeamCompletion {
        size: size_of::<SeamCompletion>() as u32,
        data: 0,
        finish: record_finish,
    };
    // SAFETY: the completion lives for the call.
    assert_eq!(unsafe { (table.deactivate)(table.data, &completion) }, 0);
    // SAFETY: the table is the one `seam_entry` made, freed once.
    unsafe { (table.free)(table.data) };
    assert!(
        LATE_THREAD_ENDED.load(std::sync::atomic::Ordering::SeqCst),
        "free returned while the plugin's own thread still ran its code"
    );
}

/// Answers the methods it holds from its action `lend` each time, and from `call_back` what the methods it is handed
/// answer to `ping`.
struct Lending {
    lent: Arc<Methods>,
}

impl Entry for Lending {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        Pending::settled(Ok(()))
    }

    fn actions(&self) -> Methods {
        let lent = self.lent.clone();
        Methods::new()
            .with("lend", move |_| {
                Ok(Some(Tree::Definition(TreeDefinition::Methods(
                    lent.clone(),
                ))))
            })
            .with("lend_twice", {
                let lent = self.lent.clone();
                move |_| {
                    let twice = || Tree::Definition(TreeDefinition::Methods(lent.clone()));
                    Ok(Some(Tree::List(vec![twice(), twice()])))
                }
            })
            .with("lend_beside_too_deep", {
                let lent = self.lent.clone();
                move |_| {
                    Ok(Some(beside_too_deep(Tree::Definition(
                        TreeDefinition::Methods(lent.clone()),
                    ))))
                }
            })
            .with("compare", |arguments| match arguments {
                Some(Tree::List(items)) => match items.as_slice() {
                    [
                        Tree::Definition(TreeDefinition::Methods(first)),
                        Tree::Definition(TreeDefinition::Methods(second)),
                    ] => Ok(Some(Tree::Boolean(Arc::ptr_eq(first, second)))),
                    other => Err(format!("compare was handed {other:?}").into()),
                },
                other => Err(format!("compare was handed {other:?}").into()),
            })
            .with("call_back", |arguments| match arguments {
                Some(Tree::Definition(TreeDefinition::Methods(handed))) => handed
                    .call("ping", None)
                    .unwrap_or_else(|| Err("the handed methods offer no ping".into())),
                other => Err(format!("call_back was handed {other:?}").into()),
            })
    }
}

fn pinging(answer: &str) -> Arc<Methods> {
    let answer = answer.to_owned();
    Arc::new(Methods::new().with("ping", move |_| Ok(Some(Tree::Text(answer.clone())))))
}

/// The entry `entry` across the seam of this binary, and the address its plugin side's table answers as its data.
fn across(entry: impl Entry + 'static) -> (Arc<dyn Entry>, usize) {
    let table =
        entry_table_of(seam_entry(|| Arc::new(entry)), "lending").expect("the table is whole");
    let side = table.data as usize;
    (entry_of_table(table), side)
}

fn lent_methods(answered: Option<MethodResult>) -> Arc<Methods> {
    match answered {
        Some(Ok(Some(Tree::Definition(TreeDefinition::Methods(methods))))) => methods,
        other => panic!("lend answered {other:?}"),
    }
}

#[test]
fn a_plugin_lets_go_of_methods_its_action_answered_once_the_host_let_go_of_every_answer_of_them() {
    let lent = pinging("pong");
    let (entry, _) = across(Lending { lent: lent.clone() });
    let actions = entry.actions();
    let held_by_the_entry = Arc::strong_count(&lent);
    let first = lent_methods(actions.call("lend", None));
    let second = lent_methods(actions.call("lend", None));
    assert_eq!(
        first.call("ping", None),
        Some(Ok(Some(Tree::Text("pong".to_owned()))))
    );
    assert_eq!(
        Arc::strong_count(&lent),
        held_by_the_entry + 1,
        "one entry, counted per answer"
    );
    drop(first);
    assert_eq!(
        Arc::strong_count(&lent),
        held_by_the_entry + 1,
        "the second answer still holds it"
    );
    drop(second);
    assert_eq!(
        Arc::strong_count(&lent),
        held_by_the_entry,
        "the plugin let go of it"
    );
}

#[test]
fn a_plugin_calls_the_hosts_methods_handed_to_its_action_and_lets_go_of_them_after() {
    let (entry, side) = across(Lending {
        lent: pinging("pong"),
    });
    let handed = pinging("the host's pong");
    let argument = Tree::Definition(TreeDefinition::Methods(handed.clone()));
    assert_eq!(
        entry.actions().call("call_back", Some(&argument)),
        Some(Ok(Some(Tree::Text("the host's pong".to_owned()))))
    );
    assert_eq!(crossings_out(side, Arc::as_ptr(&handed) as usize), 0);
}

#[test]
fn a_definition_crossed_twice_is_one_stand_in_on_either_side_let_go_of_once_for_both() {
    let lent = pinging("pong");
    let (entry, side) = across(Lending { lent: lent.clone() });
    let actions = entry.actions();
    let held_by_the_entry = Arc::strong_count(&lent);
    let answered = actions.call("lend_twice", None);
    let Some(Ok(Some(Tree::List(items)))) = &answered else {
        panic!("lend_twice answered {answered:?}");
    };
    let [
        Tree::Definition(TreeDefinition::Methods(first)),
        Tree::Definition(TreeDefinition::Methods(second)),
    ] = items.as_slice()
    else {
        panic!("lend_twice answered {items:?}");
    };
    assert!(Arc::ptr_eq(first, second), "the host made one stand-in");
    drop(answered);
    assert_eq!(
        Arc::strong_count(&lent),
        held_by_the_entry,
        "both crossings let go of"
    );
    let handed = pinging("the host's pong");
    let twice = || Tree::Definition(TreeDefinition::Methods(handed.clone()));
    let argument = Tree::List(vec![twice(), twice()]);
    assert_eq!(
        actions.call("compare", Some(&argument)),
        Some(Ok(Some(Tree::Boolean(true)))),
        "the plugin made one stand-in"
    );
    assert_eq!(crossings_out(side, Arc::as_ptr(&handed) as usize), 0);
}

#[test]
fn a_binarys_prepared_calls_are_released_at_its_unload_while_a_definition_of_it_lives_on() {
    use crate::host::description::{DescribedAnswer, Inputs, Value};
    let native = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build")
        .join("native");
    let library = |name: &str| native.join(format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"));
    let reader = crate::standard::StandardContractsReader::load(library("weivel_standard"))
        .expect("the standard's reader loads");
    let host = Host::create(
        &core_binary(),
        HostOptions {
            scheduler: HostScheduler::NoClock,
            contracts_reader: Some(Arc::new(reader)),
            ..HostOptions::default()
        },
    )
    .unwrap();
    let declaration = described_declaration(&library("weivel_standard"));
    let loaded = host
        .load_library(&library("weivel_standard_described"), &declaration)
        .expect("the described library loads");
    let mirror = loaded
        .described("described-mirror")
        .expect("the mirror is bound");
    let negated = mirror.call(
        "negate",
        &Inputs::from([("number".to_owned(), Value::I64(5))]),
    );
    assert!(
        matches!(negated, Ok(DescribedAnswer::Answered(_))),
        "{negated:?}"
    );
    assert!(!mirror.calls_released());
    assert_eq!(host.unload_library(&loaded), Ok(true));
    drop(loaded);
    assert!(mirror.calls_released());
    host.destroy().wait();
}

/// What the plugin of [`Stashing`] stashed past its own free, as a plugin's static keeps what it was handed.
static STASHED: Mutex<Vec<Tree>> = Mutex::new(Vec::new());

/// Stashes in [`STASHED`] what its action `stash` is handed, and never lets go of it.
struct Stashing;

impl Entry for Stashing {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        Pending::settled(Ok(()))
    }

    fn actions(&self) -> Methods {
        Methods::new().with("stash", |arguments| {
            STASHED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend(arguments.cloned());
            Ok(None)
        })
    }
}

#[test]
fn what_the_host_crossed_to_a_plugin_is_forgotten_once_the_plugins_side_is_freed() {
    let (entry, side) = across(Stashing);
    let handed = pinging("the host's pong");
    let address = Arc::as_ptr(&handed) as usize;
    let argument = Tree::Definition(TreeDefinition::Methods(handed.clone()));
    assert_eq!(
        entry.actions().call("stash", Some(&argument)),
        Some(Ok(None))
    );
    assert_eq!(crossings_out(side, address), 1);
    drop(entry);
    let freed_by = std::time::Instant::now() + Duration::from_secs(10);
    let forgotten = || crossings_out(side, address) == 0 && Arc::strong_count(&handed) == 2;
    while !forgotten() && std::time::Instant::now() < freed_by {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(crossings_out(side, address), 0);
    assert_eq!(
        Arc::strong_count(&handed),
        2,
        "the host let go of its own definition"
    );
    STASHED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clear();
}

/// `definition` in a list beside a tree nested one level past the seam's limit, which no encoding crosses.
fn beside_too_deep(definition: Tree) -> Tree {
    let too_deep =
        (0..super::trees::DEPTH_LIMIT).fold(Tree::Null, |inner, _| Tree::List(vec![inner]));
    Tree::List(vec![definition, too_deep])
}

#[test]
fn a_refused_encoding_undoes_the_crossings_it_counted_on_either_side() {
    let lent = pinging("pong");
    let (entry, side) = across(Lending { lent: lent.clone() });
    let actions = entry.actions();
    let held_by_the_entry = Arc::strong_count(&lent);
    assert!(matches!(
        actions.call("lend_beside_too_deep", None),
        Some(Err(_))
    ));
    assert_eq!(
        Arc::strong_count(&lent),
        held_by_the_entry,
        "the plugin undid the crossing its refused answer counted"
    );
    let handed = pinging("the host's pong");
    let argument = beside_too_deep(Tree::Definition(TreeDefinition::Methods(handed.clone())));
    assert!(matches!(
        actions.call("call_back", Some(&argument)),
        Some(Err(_))
    ));
    assert_eq!(crossings_out(side, Arc::as_ptr(&handed) as usize), 0);
}
