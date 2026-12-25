//! The host a benchmark runs in, composed as a program composes one: its timer armed on the system scheduler, the
//! standard's reader of a library's text, the libraries a benchmark loads, and a provider and a consumer activated in it.

use std::path::PathBuf;
use std::sync::Arc;

use super::BenchmarkFailure;
use crate::context::{Context, Object, Pending};
use crate::core::{CoreBinary, EdgeSource, Handle, Manifest, ServiceOffer, ServiceWant};
use crate::host::{
    ActivationState, Entry, Finished, Host, HostOptions, LibraryContract, LibraryDeclaration,
    LibraryFunction, LibraryServiceDeclaration,
};
use crate::standard::StandardContractsReader;

/// Where the native files a benchmark loads lie.
#[derive(Debug, Clone)]
pub struct BenchmarkFiles {
    /// The core's shared library.
    pub core: PathBuf,
    /// The standard's shared library, whose reader the host takes.
    pub standard: PathBuf,
    /// The core's `echo` test library.
    pub echo: PathBuf,
    /// The standard's `described` test library.
    pub described: PathBuf,
}

pub(crate) const ARITHMETIC_ID: &str = "provider:arithmetic";
pub(crate) const ECHO_ID: &str = "echo-bytes";
pub(crate) const ECHO_DEFINITION_ID: &str = "echo";
pub(crate) const MIRROR_ID: &str = "described-mirror";

/// An entry whose activate settles at once, successfully.
struct Settles;

impl Entry for Settles {
    fn activate(&self, _: &Context) -> Pending<Finished> {
        Pending::settled(Ok(()))
    }
}

fn manifest(import_name: &str, provides: &[&str], consumes: &[&str]) -> Manifest {
    Manifest {
        import_name: import_name.to_owned(),
        services_provided: provides
            .iter()
            .map(|id| ServiceOffer {
                id: (*id).to_owned(),
                attributes: Vec::new(),
            })
            .collect(),
        services_consumed: consumes
            .iter()
            .map(|id| ServiceWant {
                id: (*id).to_owned(),
                provider: None,
                optional: Some(true),
                degradable: Some(false),
                constraints: Vec::new(),
            })
            .collect(),
        ..Manifest::default()
    }
}

fn definition(id: &str) -> LibraryServiceDeclaration {
    LibraryServiceDeclaration {
        id: id.to_owned(),
        functions: Vec::new(),
        revision: 1,
        host_only: false,
    }
}

/// The echo library's `echo_echo` as a bytes service.
pub(crate) fn echo_declaration() -> LibraryDeclaration {
    LibraryDeclaration {
        import_name: "echo".to_owned(),
        version: "0.1.0".to_owned(),
        release: Some("echo_release".to_owned()),
        services: vec![LibraryServiceDeclaration {
            functions: vec![LibraryFunction {
                name: "echo".to_owned(),
                symbol: "echo_echo".to_owned(),
                context: 0,
            }],
            ..definition(ECHO_ID)
        }],
        ..LibraryDeclaration::default()
    }
}

/// The echo library's definition.
pub(crate) fn echo_definition_declaration() -> LibraryDeclaration {
    LibraryDeclaration {
        import_name: "echo".to_owned(),
        version: "0.2.0".to_owned(),
        services: vec![definition(ECHO_DEFINITION_ID)],
        described_by: Some("echo_contracts".to_owned()),
        ..LibraryDeclaration::default()
    }
}

/// The described library, whose mirror a benchmark calls.
pub(crate) fn mirror_declaration() -> LibraryDeclaration {
    LibraryDeclaration {
        import_name: "described".to_owned(),
        version: "1.0.0".to_owned(),
        services: vec![definition(MIRROR_ID), definition("described-walker")],
        contracts: vec![LibraryContract {
            capability: "described.mirroring".to_owned(),
            revision: 1,
        }],
        described_by: Some("described_contracts".to_owned()),
        ..LibraryDeclaration::default()
    }
}

/// A host, with a provider and a consumer activated in it, destroyed when dropped.
pub(crate) struct World {
    pub(crate) host: Host,
    pub(crate) provider: Context,
    pub(crate) consumer: Context,
}

impl World {
    /// Makes the host, loads each library at its path under its declaration, then registers and activates the
    /// provider and the consumer.
    pub(crate) fn create(
        files: &BenchmarkFiles,
        libraries: &[(PathBuf, LibraryDeclaration)],
    ) -> Result<World, BenchmarkFailure> {
        let binary = CoreBinary::load(&files.core)
            .map_err(|failure| BenchmarkFailure(format!("the core did not load: {failure}")))?;
        let reader = StandardContractsReader::load(&files.standard)
            .map_err(|failure| BenchmarkFailure(format!("the standard did not load: {failure}")))?;
        let host = Host::create(
            &binary,
            HostOptions {
                contracts_reader: Some(Arc::new(reader)),
                ..HostOptions::default()
            },
        )
        .map_err(|answer| BenchmarkFailure(format!("the host was refused: {answer:?}")))?;
        let world = World::populated(host.clone(), libraries);
        if world.is_err() {
            host.destroy().wait();
        }
        world
    }

    fn populated(
        host: Host,
        libraries: &[(PathBuf, LibraryDeclaration)],
    ) -> Result<World, BenchmarkFailure> {
        for (path, declaration) in libraries {
            host.load_library(path, declaration).map_err(|answer| {
                BenchmarkFailure(format!("{} did not load: {answer:?}", path.display()))
            })?;
        }
        let consumed = [ARITHMETIC_ID, ECHO_ID, ECHO_DEFINITION_ID, MIRROR_ID];
        let provider = register(&host, manifest("provider", &[ARITHMETIC_ID], &[]))?;
        let consumer = register(&host, manifest("consumer", &[], &consumed))?;
        activate(&host, &[provider, consumer])?;
        let context = |plugin: Handle| {
            host.context(plugin)
                .ok_or_else(|| BenchmarkFailure(format!("plugin {} has no context", plugin.0)))
        };
        Ok(World {
            provider: context(provider)?,
            consumer: context(consumer)?,
            host,
        })
    }

    /// The object the consumer resolves under `id`.
    pub(crate) fn resolved(&self, id: &str) -> Result<Object, BenchmarkFailure> {
        self.consumer.get(id).map_err(|answer| {
            BenchmarkFailure(format!("the consumer could not get {id}: {answer:?}"))
        })
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.host.destroy().wait();
    }
}

fn register(host: &Host, manifest: Manifest) -> Result<Handle, BenchmarkFailure> {
    let name = manifest.import_name.clone();
    host.register(manifest, Arc::new(Settles))
        .map_err(|answer| BenchmarkFailure(format!("{name} was not registered: {answer:?}")))
}

fn activate(host: &Host, plugins: &[Handle]) -> Result<(), BenchmarkFailure> {
    let activation = host
        .activate(plugins, EdgeSource::CAPABILITIES)
        .map_err(|answer| BenchmarkFailure(format!("the activation was refused: {answer:?}")))?;
    for outcome in &activation.outcomes {
        let outcome = outcome.wait();
        if outcome.state != ActivationState::Active {
            return Err(BenchmarkFailure(format!(
                "plugin {} ended {:?}: {:?}",
                outcome.plugin.0, outcome.state, outcome.refusal
            )));
        }
    }
    Ok(())
}
