//! Libraries as host services beyond what the layer vectors witness: a text on a host given no reader, a bound definition
//! called once its library's caller let go of everything, a library of contracts alone, ids the host holds already, and
//! bytes services after an unload.

use std::ffi::CStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use weivel_rust::context::Object;
use weivel_rust::core::Answer;
use weivel_rust::host::{
    BoundDefinition, CallStatus, ContractsReader, DescribedAnswer, DescribedDefinition, Host,
    HostOptions, HostScheduler, Inputs, LibraryAnswer, LibraryContract, LibraryContracts,
    LibraryDeclaration, LibraryFunction, LibraryService, LibraryServiceDeclaration,
    ReadLibraryContract, Value,
};

use crate::kept_host;
use crate::support::{described_declaration, shared_library, standard_contracts_reader};

pub use crate::ONE_AT_A_TIME;

pub fn described_host() -> Host {
    kept_host(
        HostScheduler::NoClock,
        HostOptions {
            contracts_reader: Some(Arc::new(standard_contracts_reader())),
            ..HostOptions::default()
        },
    )
    .0
}

#[test]
fn every_definition_of_a_library_whose_text_agrees_is_bound() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let host = described_host();
    let loaded = host
        .load_library(
            &shared_library("weivel_standard_described"),
            &described_declaration(),
        )
        .expect("the described library loads");
    let services = loaded.services();
    assert_eq!(services.len(), 2);
    assert!(
        services
            .iter()
            .all(|(_, object)| object.is::<BoundDefinition>())
    );
    host.destroy().wait();
}

/// Nothing of the caller's is left but the definition: not the reader, the declaration nor the loaded library. The host
/// keeps what the text was read into, or the call would read a description that is gone.
#[test]
fn a_bound_definition_is_called_once_its_loader_let_go_of_everything() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let host = described_host();
    let mirror = host
        .load_library(
            &shared_library("weivel_standard_described"),
            &described_declaration(),
        )
        .expect("the described library loads")
        .described("described-mirror")
        .expect("the mirror is bound");
    let _overwriting: Vec<Vec<u8>> = (1..512).map(|length| vec![0xA5; length * 64]).collect();
    let negated = mirror.call(
        "negate",
        &Inputs::from([("number".to_owned(), Value::I64(5))]),
    );
    let Ok(DescribedAnswer::Answered(answers)) = negated else {
        panic!("negate answered {negated:?}");
    };
    assert_eq!(answers.value(), Some(&Value::I64(-5)));
    host.destroy().wait();
}

/// The standard's reader, counting the sets it read that are still kept.
struct Counting {
    reader: weivel_rust::standard::StandardContractsReader,
    kept: Arc<AtomicUsize>,
}

struct Counted {
    contracts: Box<dyn LibraryContracts>,
    kept: Arc<AtomicUsize>,
}

impl ContractsReader for Counting {
    fn read(&self, text: &CStr) -> Result<Box<dyn LibraryContracts>, Answer> {
        let contracts = self.reader.read(text)?;
        self.kept.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Counted {
            contracts,
            kept: self.kept.clone(),
        }))
    }

    fn check_description(&self, described: &DescribedDefinition) -> Result<(), Answer> {
        self.reader.check_description(described)
    }
}

impl LibraryContracts for Counted {
    fn check(&self, declaration: &LibraryDeclaration) -> Result<(), Answer> {
        self.contracts.check(declaration)
    }

    fn check_definitions(
        &self,
        declaration: &LibraryDeclaration,
        definitions: &[usize],
    ) -> Result<(), Answer> {
        self.contracts.check_definitions(declaration, definitions)
    }

    fn named(&self, id: &str) -> Option<ReadLibraryContract> {
        self.contracts.named(id)
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.kept.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A reader whose contracts, asked for one, destroy the host from another thread and wait for it before they answer.
struct Destroying {
    counting: Counting,
    host: Arc<OnceLock<Host>>,
}

struct Outlasting {
    contracts: Box<dyn LibraryContracts>,
    host: Arc<OnceLock<Host>>,
}

impl ContractsReader for Destroying {
    fn read(&self, text: &CStr) -> Result<Box<dyn LibraryContracts>, Answer> {
        Ok(Box::new(Outlasting {
            contracts: self.counting.read(text)?,
            host: self.host.clone(),
        }))
    }

    fn check_description(&self, described: &DescribedDefinition) -> Result<(), Answer> {
        self.counting.check_description(described)
    }
}

impl LibraryContracts for Outlasting {
    fn check(&self, declaration: &LibraryDeclaration) -> Result<(), Answer> {
        self.contracts.check(declaration)
    }

    fn check_definitions(
        &self,
        declaration: &LibraryDeclaration,
        definitions: &[usize],
    ) -> Result<(), Answer> {
        self.contracts.check_definitions(declaration, definitions)
    }

    fn named(&self, id: &str) -> Option<ReadLibraryContract> {
        let host = self.host.get().expect("the host stands").clone();
        let (called, destroyed) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            host.destroy().wait();
            let _ = called.send(());
        });
        let _ = destroyed.recv_timeout(Duration::from_secs(2));
        self.contracts.named(id)
    }
}

/// Were the binary let go of between a contract's look up and its reading, the destroy would free the description
/// under the load.
#[test]
fn a_destroy_during_a_load_frees_no_contract_the_load_still_reads() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = Arc::new(AtomicUsize::new(0));
    let standing = Arc::new(OnceLock::new());
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            contracts_reader: Some(Arc::new(Destroying {
                counting: Counting {
                    reader: standard_contracts_reader(),
                    kept: kept.clone(),
                },
                host: standing.clone(),
            })),
            ..HostOptions::default()
        },
    );
    assert!(standing.set(host.clone()).is_ok());
    let loaded = host.load_library(
        &shared_library("weivel_standard_described"),
        &contracts_only(),
    );
    assert!(
        matches!(loaded, Err(Answer::Destroyed)),
        "the load answered {:?}",
        loaded.err()
    );
    host.destroy().wait();
    assert_eq!(kept.load(Ordering::SeqCst), 0, "the last reading let go");
}

#[test]
fn a_text_is_kept_while_a_definition_of_an_unloaded_library_is_held_and_no_longer() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let kept = Arc::new(AtomicUsize::new(0));
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            contracts_reader: Some(Arc::new(Counting {
                reader: standard_contracts_reader(),
                kept: kept.clone(),
            })),
            ..HostOptions::default()
        },
    );
    let load = || {
        host.load_library(
            &shared_library("weivel_standard_described"),
            &described_declaration(),
        )
        .expect("the described library loads")
    };
    assert_eq!(host.unload_library(&load()), Ok(true));
    assert_eq!(kept.load(Ordering::SeqCst), 0, "nothing held it");
    let unheld = load();
    let bound = unheld.described("described-mirror").expect("it is bound");
    assert_eq!(host.unload_library(&unheld), Ok(true));
    let refused = bound
        .call(
            "negate",
            &Inputs::from([("number".to_owned(), Value::I64(5))]),
        )
        .expect_err("a closed library is called no more");
    assert_eq!(refused.status, CallStatus::Unloaded);
    assert_eq!(
        kept.load(Ordering::SeqCst),
        0,
        "what is left over keeps nothing"
    );
    let loaded = load();
    let context = host.host_context().expect("the host has its own context");
    let mirror = context
        .get("described-mirror")
        .expect("the mirror is served");
    assert_eq!(host.unload_library(&loaded), Ok(true));
    drop(loaded);
    assert_eq!(kept.load(Ordering::SeqCst), 1, "the holding keeps it");
    drop(mirror);
    host.destroy().wait();
    assert_eq!(kept.load(Ordering::SeqCst), 0, "the destroy ends it");
}

fn declared_by(described_by: &str) -> LibraryDeclaration {
    LibraryDeclaration {
        described_by: Some(described_by.to_owned()),
        ..described_declaration()
    }
}

fn mistake_of(host: &Host, declaration: &LibraryDeclaration) -> String {
    match host.load_library(&shared_library("weivel_standard_described"), declaration) {
        Err(Answer::Mistake(detail)) => detail,
        other => panic!("the load answered {other:?}"),
    }
}

#[test]
fn a_refused_text_says_which_line_or_entry_is_wrong() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let host = described_host();
    let newer = mistake_of(&host, &declared_by("described_newer_contracts"));
    assert!(newer.contains("line 1"), "{newer}");
    let swapped = mistake_of(&host, &declared_by("described_swapped_contracts"));
    assert!(swapped.contains("services[0]"), "{swapped}");
    let mut unlisted = described_declaration();
    unlisted.contracts.clear();
    let unlisted = mistake_of(&host, &unlisted);
    assert!(unlisted.contains("described.mirroring"), "{unlisted}");
    host.destroy().wait();
}

#[test]
fn a_text_on_a_host_given_no_reader_fails_the_load() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    for declaration in [described_declaration(), contracts_only()] {
        let mistake = mistake_of(&host, &declaration);
        assert!(
            mistake.contains("HostOptions::contracts_reader"),
            "{mistake}"
        );
    }
    host.destroy().wait();
}

#[test]
fn a_library_without_a_text_cannot_declare_what_one_describes_and_the_other_way_round() {
    let host = described_host();
    let mut undescribed = described_declaration();
    undescribed.described_by = None;
    assert!(mistake_of(&host, &undescribed).contains("names no text"));
    let mut undeclared = echo_bytes();
    undeclared.described_by = Some("echo_contracts".to_owned());
    assert!(mistake_of(&host, &undeclared).contains("nothing it could describe"));
    host.destroy().wait();
}

fn contracts_only() -> LibraryDeclaration {
    LibraryDeclaration {
        import_name: "described".to_owned(),
        version: "1.0.0".to_owned(),
        contracts: vec![LibraryContract {
            revision: 1,
            capability: "described.mirroring".to_owned(),
        }],
        described_by: Some("described_published_contracts".to_owned()),
        ..LibraryDeclaration::default()
    }
}

#[test]
fn a_service_kept_for_the_host_is_bound_for_it_and_registered_for_nobody() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let host = described_host();
    let mut declared = described_declaration();
    declared.services[1].host_only = true;
    let loaded = host
        .load_library(&shared_library("weivel_standard_described"), &declared)
        .expect("the described library loads");
    assert!(loaded.described("described-walker").is_some());
    let context = host.host_context().expect("the host has its own context");
    let reached = |id| context.get(id);
    assert!(matches!(reached("described-walker"), Err(Answer::Absent)));
    assert!(reached("described-mirror").is_ok());
    host.destroy().wait();
}

#[test]
fn a_library_of_contracts_alone_loads_and_registers_nothing() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            contracts_reader: Some(Arc::new(standard_contracts_reader())),
            ..HostOptions::default()
        },
    );
    let contracts_only = contracts_only();
    let loaded = host
        .load_library(
            &shared_library("weivel_standard_described"),
            &contracts_only,
        )
        .expect("a library of contracts alone loads");
    assert!(loaded.services().is_empty());
    assert_eq!(loaded.declaration().contracts, contracts_only.contracts);
    assert_eq!(host.unload_library(&loaded), Ok(true));
    host.destroy().wait();
}

fn echo_bytes() -> LibraryDeclaration {
    LibraryDeclaration {
        import_name: "echo".to_owned(),
        version: "1.0.0".to_owned(),
        release: Some("echo_release".to_owned()),
        services: vec![LibraryServiceDeclaration {
            revision: 1,
            host_only: false,
            id: "echo-bytes".to_owned(),
            functions: vec![LibraryFunction {
                name: "echo".to_owned(),
                symbol: "echo_echo".to_owned(),
                context: 0,
            }],
        }],
        ..LibraryDeclaration::default()
    }
}

#[test]
fn a_service_or_a_contract_of_no_revision_refuses_the_load() {
    let host = described_host();
    let path = shared_library("weivel_standard_described");
    let mut service = described_declaration();
    service.services[0].revision = 0;
    let mut contract = described_declaration();
    contract.contracts[0].revision = 0;
    for declaration in [service, contract] {
        let Err(Answer::Mistake(mistake)) = host.load_library(&path, &declaration) else {
            panic!("a declaration of no revision loaded");
        };
        assert!(mistake.contains("states no revision"), "{mistake}");
    }
}

#[test]
fn a_bytes_service_answers_in_place_and_nothing_once_unloaded() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let loaded = host
        .load_library(&shared_library("weivel_standard_echo"), &echo_bytes())
        .expect("the echo library loads");
    let (_, object) = loaded.services().remove(0);
    let service = object
        .downcast_ref::<LibraryService>()
        .expect("a bytes service");
    match service.call("echo", b"kept") {
        LibraryAnswer::Returned(bytes) => assert_eq!(&*bytes, b"kept"),
        other => panic!("the call answered {other:?}"),
    }
    assert!(matches!(
        service.call("absent", b""),
        LibraryAnswer::NoSuchFunction
    ));
    assert_eq!(host.unload_library(&loaded), Ok(true));
    assert_eq!(host.unload_library(&loaded), Ok(false));
    assert!(matches!(
        service.call("echo", b"late"),
        LibraryAnswer::Unloaded
    ));
    host.destroy().wait();
}

#[test]
fn an_id_the_host_holds_already_refuses_the_load_and_the_host_service() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let own: Object = Arc::new(());
    let service = host.register_host_service("echo-bytes", own).unwrap();
    let refused = host.load_library(&shared_library("weivel_standard_echo"), &echo_bytes());
    assert!(matches!(refused, Err(Answer::Mistake(_))), "{refused:?}");
    service.unregister().unwrap();
    let _loaded = host
        .load_library(&shared_library("weivel_standard_echo"), &echo_bytes())
        .expect("the id is free again");
    let clashing = host.register_host_service("echo-bytes", Arc::new(()));
    assert!(matches!(clashing, Err(Answer::Mistake(_))), "{clashing:?}");
    host.destroy().wait();
}

#[test]
fn a_library_another_host_loaded_is_not_unloaded() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (loading, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let (other, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let loaded = loading
        .load_library(&shared_library("weivel_standard_echo"), &echo_bytes())
        .unwrap();
    assert!(matches!(
        other.unload_library(&loaded),
        Err(Answer::Mistake(_))
    ));
    loading.destroy().wait();
    other.destroy().wait();
}
