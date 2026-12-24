//! Services the host offers each plugin on its own, the object a plugin registered answered by name, and a provide
//! held to the contract a loaded library publishes, in process.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use weivel_rust::context::{Object, PluginEvent, ServiceWatcher, WantLimits};
use weivel_rust::core::{Answer, EdgeSource, Handle, Manifest, ServiceOffer, ServiceWant};
use weivel_rust::host::{
    ActivationState, BoundDefinition, CallStatus, DescribedAnswer, Host, HostOptions,
    HostScheduler, Inputs, LibraryContract, LibraryDeclaration, Methods, Value,
};

use crate::support::shared_library;
use crate::{Held, ONE_AT_A_TIME, Settles, kept_host};

fn consuming(name: &str, id: &str) -> Manifest {
    Manifest {
        import_name: name.to_owned(),
        services_consumed: vec![ServiceWant {
            id: id.to_owned(),
            provider: None,
            optional: Some(true),
            degradable: None,
            constraints: Vec::new(),
        }],
        ..Manifest::default()
    }
}

fn activated(host: &Host, names: &[&str], id: &str) -> Vec<Handle> {
    let plugins: Vec<Handle> = names
        .iter()
        .map(|name| {
            host.register(consuming(name, id), Arc::new(Settles))
                .expect("the plugin registers")
        })
        .collect();
    let activation = host
        .activate(&plugins, EdgeSource::SERVICES)
        .expect("the plan is drawn");
    for outcome in &activation.outcomes {
        outcome.wait();
    }
    plugins
}

fn got(host: &Host, plugin: Handle, id: &str) -> Result<Object, Answer> {
    host.context(plugin)
        .expect("the plugin has its context")
        .get(id)
}

#[test]
fn a_service_withheld_from_one_plugin_is_absent_to_it_alone() {
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let plugins = activated(&host, &["built-later", "other"], "shared.config");
    let shared: Object = Arc::new(7_u32);
    host.register_host_service("shared.config", shared.clone())
        .expect("the host registers it for every plugin");
    host.withhold_from_plugin(plugins[0], "shared.config")
        .expect("the host holds the plugin");
    assert!(matches!(
        got(&host, plugins[0], "shared.config"),
        Err(Answer::Absent)
    ));
    let listed = |plugin| host.context(plugin).unwrap().ids().unwrap();
    assert!(!listed(plugins[0]).contains(&"shared.config".to_owned()));
    assert!(listed(plugins[1]).contains(&"shared.config".to_owned()));
    let reached = got(&host, plugins[1], "shared.config").expect("the other plugin reaches it");
    assert!(Arc::ptr_eq(&reached, &shared));
    assert!(matches!(
        host.withhold_from_plugin(Handle(0), "shared.config"),
        Err(Answer::Mistake(_))
    ));
}

#[test]
fn a_want_of_a_withheld_service_ends_absent_and_not_with_the_cores_refusal() {
    let (host, _) = kept_host(HostScheduler::System, HostOptions::default());
    let plugins = activated(&host, &["built-later", "other"], "shared.config");
    host.withhold_from_plugin(plugins[0], "shared.config")
        .expect("the host holds the plugin");
    let settled = |plugin| {
        let context = host.context(plugin).expect("the plugin has its context");
        let want = context.want("shared.config", WantLimits::timeout(20));
        want.settlement().wait()
    };
    assert!(matches!(settled(plugins[0]), Err(Answer::Absent)));
    assert!(matches!(settled(plugins[1]), Err(Answer::Refused { .. })));
}

/// Tells every change it hears.
struct Changes(Arc<Mutex<Vec<&'static str>>>);

impl ServiceWatcher for Changes {
    fn registered(&self, _service: &Object) {
        self.0.lock().unwrap().push("registered");
    }

    fn unregistered(&self) {
        self.0.lock().unwrap().push("unregistered");
    }
}

#[test]
fn an_owner_awaiting_releases_waits_for_no_plugin_its_service_was_withheld_from() {
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let consumer = activated(&host, &["consumer"], "owner:feed")[0];
    let manifest = Manifest {
        import_name: "owner".to_owned(),
        services_provided: vec![ServiceOffer {
            id: "owner:feed".to_owned(),
            attributes: Vec::new(),
        }],
        ..Manifest::default()
    };
    let owner = host
        .register(manifest, Arc::new(Settles))
        .expect("the owner registers");
    let activation = host
        .activate(&[owner], EdgeSource::SERVICES)
        .expect("the plan is drawn");
    activation.outcomes[0].wait();
    let owning = host.context(owner).expect("the owner has its context");
    let released = Arc::new(AtomicBool::new(false));
    let hearing = released.clone();
    let _listening = owning.listen(move |event| {
        if matches!(event, PluginEvent::HoldingsReleased { .. }) {
            hearing.store(true, Ordering::SeqCst);
        }
    });
    let registration = owning
        .register_awaiting_releases("owner:feed", Arc::new(7_u32))
        .expect("the service registers");
    host.withhold_from_plugin(consumer, "owner:feed")
        .expect("the host holds the consumer");
    let reaching = host
        .context(consumer)
        .expect("the consumer has its context");
    let changes = Arc::new(Mutex::new(Vec::new()));
    let _watching = reaching
        .watch("owner:feed", Arc::new(Changes(changes.clone())))
        .expect("the watch is made");
    assert!(matches!(reaching.get("owner:feed"), Err(Answer::Absent)));
    let want = reaching.want("owner:feed", WantLimits::default());
    assert!(matches!(want.settlement().wait(), Err(Answer::Absent)));
    registration.unregister().expect("the owner unregisters it");
    assert!(released.load(Ordering::SeqCst));
    assert!(changes.lock().unwrap().is_empty());
}

#[test]
fn a_service_offered_to_one_plugin_reaches_it_alone_until_it_is_withdrawn() {
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let plugins = activated(&host, &["alpha", "beta"], "shared.config");
    let (alpha, beta) = (plugins[0], plugins[1]);
    let offered: Object = Arc::new(7_u32);
    let offer = host
        .offer_to_plugin(alpha, "shared.config", offered.clone())
        .expect("the service is offered");
    let reached = got(&host, alpha, "shared.config").expect("alpha reaches its own");
    assert!(Arc::ptr_eq(&reached, &offered));
    assert_eq!(
        got(&host, beta, "shared.config").err(),
        Some(Answer::Absent)
    );
    assert!(matches!(
        host.offer_to_plugin(alpha, "shared.config", offered.clone()),
        Err(Answer::Mistake(_))
    ));
    assert!(matches!(
        host.register_host_service("shared.config", offered),
        Err(Answer::Mistake(_))
    ));
    assert_eq!(offer.withdraw(), Ok(true));
    assert_eq!(offer.withdraw(), Ok(false));
    assert!(got(&host, alpha, "shared.config").is_err());
    host.destroy().wait();
}

#[test]
fn the_object_a_plugin_registered_is_answered_to_the_host_by_its_plugin_alone() {
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let plugins = activated(&host, &["alpha", "beta"], "alpha:accounts");
    let methods: Object =
        Arc::new(Methods::new().with("login", |arguments| Ok(arguments.cloned())));
    let _registration = host
        .context(plugins[0])
        .expect("alpha has its context")
        .register("alpha:accounts", methods.clone())
        .expect("alpha registers its service");
    let answered = host
        .service_registered_by(plugins[0], "alpha:accounts")
        .expect("alpha's registration is answered");
    assert!(Arc::ptr_eq(&answered, &methods));
    assert!(
        host.service_registered_by(plugins[1], "alpha:accounts")
            .is_none()
    );
    host.destroy().wait();
    assert!(
        host.service_registered_by(plugins[0], "alpha:accounts")
            .is_none()
    );
}

fn contract_of(capability: &str) -> LibraryDeclaration {
    LibraryDeclaration {
        import_name: "described".to_owned(),
        version: "1.0.0".to_owned(),
        release: None,
        services: Vec::new(),
        contracts: vec![LibraryContract {
            revision: 1,
            capability: capability.to_owned(),
            description: "described_mirror_description".to_owned(),
        }],
    }
}

#[test]
fn a_provide_short_of_a_published_contract_is_refused_until_the_contract_is_unloaded() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            description_check: Some(Arc::new(crate::support::standard_descriptions())),
            ..HostOptions::default()
        },
    );
    let held = Arc::new(Held::default());
    let plugin = host
        .register(
            Manifest {
                import_name: "alpha".to_owned(),
                capabilities_provided: vec!["described.mirroring".to_owned()],
                ..Manifest::default()
            },
            held.clone(),
        )
        .expect("the plugin registers");
    let library = host
        .load_library(
            &shared_library("weivel_standard_described"),
            &contract_of("described.mirroring"),
        )
        .expect("the contract loads");
    assert!(matches!(
        host.load_library(
            &shared_library("weivel_standard_described"),
            &contract_of("described.mirroring")
        ),
        Err(Answer::Mistake(_))
    ));
    let reading = host
        .load_entry(
            &shared_library("weivel_test_plugins"),
            Some("contract_enums_entry"),
        )
        .expect("the reading plugin loads");
    let reader = host
        .register(
            Manifest {
                import_name: "reader".to_owned(),
                ..Manifest::default()
            },
            reading.clone(),
        )
        .expect("the reading plugin registers");
    let activation = host
        .activate(&[plugin, reader], EdgeSource::CAPABILITIES)
        .expect("the plan is drawn");
    let context = host.context(plugin).expect("the plugin has its context");
    let dark = context
        .capability_enums("described.mirroring")
        .and_then(|enums| enums.number("described_shade", "DESCRIBED_SHADE_DARK"))
        .expect("the contract's enums are published");
    activation.outcomes[1].wait();
    assert_eq!(
        reading.actions().call("shade", None),
        Some(Ok(Some(weivel_rust::host::Tree::Number(f64::from(dark))))),
        "a plugin across the seam reads the same enums"
    );
    let refused = context.provide("described.mirroring", Arc::new(Methods::new()));
    assert!(
        matches!(&refused, Err(Answer::ContractMismatch { capability, .. }) if capability == "described.mirroring"),
        "{refused:?}"
    );
    assert_eq!(host.unload_library(&library), Ok(true));
    assert!(context.capability_enums("described.mirroring").is_none());
    assert_eq!(
        context.provide("described.mirroring", Arc::new(Methods::new())),
        Ok(())
    );
    if let Some(settle) = held.settle.lock().unwrap().take() {
        settle.settle(Ok(()));
    }
    activation.outcomes[0].wait();
    host.destroy().wait();
}

#[test]
fn a_c_definition_a_plugin_provides_across_the_seam_is_held_to_the_contract_and_answers() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            description_check: Some(Arc::new(crate::support::standard_descriptions())),
            ..HostOptions::default()
        },
    );
    let probe_contract = LibraryDeclaration {
        import_name: "wire-contracts".to_owned(),
        version: "1.0.0".to_owned(),
        release: None,
        services: Vec::new(),
        contracts: vec![LibraryContract {
            revision: 1,
            capability: "probe".to_owned(),
            description: "wire_probe_description".to_owned(),
        }],
    };
    let _library = host
        .load_library(
            &shared_library("weivel_standard_wire_probe"),
            &probe_contract,
        )
        .expect("the probe's contract loads");
    let entry = host
        .load_entry(
            &shared_library("weivel_test_plugins"),
            Some("c_probe_entry"),
        )
        .expect("the providing plugin loads");
    let plugin = host
        .register(
            Manifest {
                import_name: "alpha".to_owned(),
                capabilities_provided: vec!["probe".to_owned()],
                ..Manifest::default()
            },
            entry,
        )
        .expect("the plugin registers");
    let activation = host
        .activate(&[plugin], EdgeSource::CAPABILITIES)
        .expect("the plan is drawn");
    let outcome = activation.outcomes[0].wait();
    assert_eq!(
        outcome.state,
        ActivationState::Active,
        "{:?}",
        outcome.refusal
    );
    let provided = host
        .context(plugin)
        .expect("the plugin has its context")
        .implementations("probe")
        .expect("the probe is provided");
    let probe = provided
        .iter()
        .find_map(|object| object.downcast_ref::<BoundDefinition>().cloned())
        .expect("the host bound the plugin's C probe from its description");
    let inputs = Inputs::from([
        ("flags".to_owned(), Value::U32(1)),
        ("big".to_owned(), Value::U64(4)),
        ("delta".to_owned(), Value::I64(-7)),
        ("ratio".to_owned(), Value::F64(9.0)),
        ("amount".to_owned(), Value::Size(2)),
    ]);
    let Ok(DescribedAnswer::Answered(answers)) = probe.call("scalars", &inputs) else {
        panic!("scalars answered nothing through the host's binding");
    };
    assert_eq!(answers.values().get("half"), Some(&Value::F64(4.5)));
    drop((probe, provided));
    host.destroy().wait();
}

/// The C definition the plugin of `symbol` provides as `capability`, bound by a host that checks descriptions, with the
/// probe's contract loaded; answers the host, the plugin and the host's binding of it.
fn provided_across(symbol: &str, capability: &str) -> (Host, Handle, BoundDefinition) {
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            description_check: Some(Arc::new(crate::support::standard_descriptions())),
            ..HostOptions::default()
        },
    );
    let entry = host
        .load_entry(&shared_library("weivel_test_plugins"), Some(symbol))
        .expect("the providing plugin loads");
    let plugin = host
        .register(
            Manifest {
                import_name: "alpha".to_owned(),
                capabilities_provided: vec![capability.to_owned()],
                ..Manifest::default()
            },
            entry,
        )
        .expect("the plugin registers");
    let activation = host
        .activate(&[plugin], EdgeSource::CAPABILITIES)
        .expect("the plan is drawn");
    let outcome = activation.outcomes[0].wait();
    assert_eq!(
        outcome.state,
        ActivationState::Active,
        "{:?}",
        outcome.refusal
    );
    let bound = host
        .context(plugin)
        .expect("the plugin has its context")
        .implementations(capability)
        .expect("the capability is provided")
        .iter()
        .find_map(|object| object.downcast_ref::<BoundDefinition>().cloned())
        .expect("the host bound the plugin's C definition");
    (host, plugin, bound)
}

fn probe_scalars() -> Inputs {
    Inputs::from([
        ("flags".to_owned(), Value::U32(1)),
        ("big".to_owned(), Value::U64(4)),
        ("delta".to_owned(), Value::I64(-7)),
        ("ratio".to_owned(), Value::F64(9.0)),
        ("amount".to_owned(), Value::Size(2)),
    ])
}

#[test]
fn a_c_definition_a_plugin_provided_answers_unloaded_once_its_plugin_is_released() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, plugin, probe) = provided_across("c_probe_entry", "probe");
    assert!(matches!(
        probe.call("scalars", &probe_scalars()),
        Ok(DescribedAnswer::Answered(_))
    ));
    assert_eq!(host.release(plugin).wait(), Ok(true));
    let refused = probe
        .call("scalars", &probe_scalars())
        .expect_err("a call after the plugin's release is refused");
    assert_eq!(refused.status, CallStatus::Unloaded);
    drop(probe);
    host.destroy().wait();
}

#[test]
fn a_definition_a_plugin_made_in_rust_and_provided_answers_unloaded_once_its_plugin_is_released() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, plugin, listener) = provided_across("made_listener_entry", "listener");
    assert!(listener.call("wake", &Inputs::new()).is_ok());
    assert_eq!(host.release(plugin).wait(), Ok(true));
    let refused = listener
        .call("wake", &Inputs::new())
        .expect_err("a call after the plugin's release is refused");
    assert_eq!(refused.status, CallStatus::Unloaded);
    drop(listener);
    host.destroy().wait();
}

#[test]
fn releasing_one_plugin_of_an_entry_leaves_what_another_plugin_of_it_provided_callable() {
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (host, _) = kept_host(
        HostScheduler::NoClock,
        HostOptions {
            description_check: Some(Arc::new(crate::support::standard_descriptions())),
            ..HostOptions::default()
        },
    );
    let entry = host
        .load_entry(
            &shared_library("weivel_test_plugins"),
            Some("c_probe_entry"),
        )
        .expect("the providing plugin loads");
    let plugins: Vec<Handle> = ["alpha", "beta"]
        .into_iter()
        .map(|name| {
            let plugin = host
                .register(
                    Manifest {
                        import_name: name.to_owned(),
                        capabilities_provided: vec!["probe".to_owned()],
                        ..Manifest::default()
                    },
                    entry.clone(),
                )
                .expect("the plugin registers");
            let activation = host
                .activate(&[plugin], EdgeSource::CAPABILITIES)
                .expect("the plan is drawn");
            assert_eq!(activation.outcomes[0].wait().state, ActivationState::Active);
            plugin
        })
        .collect();
    let provided_by = |plugin: Handle| {
        host.implementation_provided_by(plugin, "probe")
            .and_then(|object| object.downcast_ref::<BoundDefinition>().cloned())
            .expect("the plugin's probe is bound")
    };
    let (alpha, beta) = (provided_by(plugins[0]), provided_by(plugins[1]));
    assert_eq!(host.release(plugins[0]).wait(), Ok(true));
    assert!(matches!(
        beta.call("scalars", &probe_scalars()),
        Ok(DescribedAnswer::Answered(_))
    ));
    let refused = alpha
        .call("scalars", &probe_scalars())
        .expect_err("the released plugin's probe is refused");
    assert_eq!(refused.status, CallStatus::Unloaded);
    drop((alpha, beta));
    host.destroy().wait();
}
