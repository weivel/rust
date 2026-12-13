//! A mirror plugin per provider another program lists, providing each of its capabilities by the engine's stand-in
//! bound as a `BoundDefinition`, as a C provider's capability reaches a Rust consumer in process. Registering,
//! activating and releasing a mirror plugin is the host's work, so the drain thread hands it to the crossing's mirror
//! worker, in the order the records came, and never runs it itself (`wire_driver.h`: a drain-thread callback never
//! blocks).

use std::ffi::{c_char, c_void};
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use super::{Mirror, Shared, locked, text_at};
use crate::context::{Context, Pending};
use crate::core::{EdgeSource, Handle, Manifest};
use crate::host::{ActivationState, BoundDefinition, Entry, Finished};
use crate::standard::wire::{self, DriverCapability};

/// The entry of a mirror plugin: its activate provides each capability by its stand-in.
struct MirrorEntry {
    provided: Vec<(String, BoundDefinition)>,
}

impl Entry for MirrorEntry {
    fn activate(&self, context: &Context) -> Pending<Finished> {
        let provided = self.provided.iter().try_for_each(|(capability, bound)| {
            context
                .provide(capability, Arc::new(bound.clone()))
                .map_err(|answer| answer.to_string())
        });
        Pending::settled(provided)
    }
}

/// Binds each capability's stand-in by its contract; `None` when one cannot be.
fn stand_ins(
    shared: &Shared,
    count: usize,
    capabilities: *const DriverCapability,
) -> Option<Vec<(String, BoundDefinition)>> {
    if capabilities.is_null() || count == 0 {
        return None;
    }
    // SAFETY: the driver hands `count` capabilities, valid for the call.
    let capabilities = unsafe { std::slice::from_raw_parts(capabilities, count) };
    capabilities
        .iter()
        .map(|capability| {
            let id = text_at(capability.capability);
            let library = shared.contract_library(&id)?;
            let definition = shared.with_wire(|wire| {
                let mut definition = std::ptr::null();
                // SAFETY: the entry is the MIRROR record's own.
                let outcome = unsafe {
                    (wire.api().stand_in)(wire.engine, capability.entry, &mut definition)
                };
                (outcome == wire::ENGINE_DONE).then_some(definition)
            })??;
            let bound = shared
                .host
                .bind_by_contract(&library, &id, definition as usize);
            match bound {
                Ok(bound) => Some((id, bound)),
                Err(answer) => {
                    shared.log.error(format!(
                        "The stand-in of {id} another program offers could not be bound, so no plugin of this one \
                         reaches it: {answer}"
                    ));
                    None
                }
            }
        })
        .collect()
}

/// Reports what became of the mirror's activation, releasing its plugin when it was refused.
fn settles(shared: &Arc<Shared>, id: u64, active: bool) {
    let mut releasing = None;
    shared.changed(|state| {
        let Some(mirror) = state.mirrors.get_mut(&id) else {
            return;
        };
        if !mirror.forgotten && !mirror.settled {
            let outcome = if active {
                wire::MIRROR_ACTIVE
            } else {
                wire::MIRROR_REFUSED
            };
            shared.with_wire(|wire| {
                // SAFETY: the mirror is the MIRROR record's, reported once.
                unsafe { (wire.api().mirrored)(wire.engine, id, outcome) };
            });
            mirror.forgotten = !active;
        }
        mirror.settled = true;
        if !active && !mirror.released {
            mirror.released = true;
            releasing = mirror.plugin;
        }
    });
    if let Some(plugin) = releasing {
        let _ = shared.host.release(plugin);
    }
}

fn registers(
    shared: &Shared,
    import_name: &str,
    identity: &str,
    provided: Vec<(String, BoundDefinition)>,
) -> Option<Handle> {
    let manifest = Manifest {
        import_name: import_name.to_owned(),
        api: 1,
        identity: Some(identity.to_owned()),
        capabilities_provided: provided
            .iter()
            .map(|(capability, _)| capability.clone())
            .collect(),
        ..Manifest::default()
    };
    match shared
        .host
        .register(manifest, Arc::new(MirrorEntry { provided }))
    {
        Ok(plugin) => Some(plugin),
        Err(answer) => {
            shared.log.error(format!(
                "The mirror of {import_name} could not be registered: {answer}"
            ));
            None
        }
    }
}

/// Starts the mirror plugin's activation, settling the mirror once its outcome is known.
fn activates(shared: &Arc<Shared>, id: u64, plugin: Handle) {
    let Ok(activation) = shared.host.activate(&[plugin], EdgeSource::CAPABILITIES) else {
        settles(shared, id, false);
        return;
    };
    let Some(outcome) = activation.outcomes.first() else {
        settles(shared, id, false);
        return;
    };
    let settling = shared.clone();
    outcome.on_settled(move |outcome| {
        settles(&settling, id, outcome.state == ActivationState::Active)
    });
}

/// The `Arc` of the shared state the context points at, one more count of it.
fn shared_arc(context: *mut c_void) -> Arc<Shared> {
    let pointer = context.cast_const().cast::<Shared>();
    // SAFETY: the context is the pointer of the crossing's `Arc<Shared>`, alive until the driver is destroyed.
    unsafe {
        Arc::increment_strong_count(pointer);
        Arc::from_raw(pointer)
    }
}

pub(super) unsafe extern "C" fn on_mirror(
    context: *mut c_void,
    connection: u64,
    id: u64,
    import_name: *const c_char,
    identity: *const c_char,
    count: usize,
    capabilities: *const DriverCapability,
) {
    let shared = shared_arc(context);
    let (import_name, identity) = (text_at(import_name), text_at(identity));
    shared.changed(|state| {
        state.mirrors.insert(
            id,
            Mirror {
                connection,
                plugin: None,
                settled: false,
                forgotten: false,
                released: false,
            },
        );
    });
    let Some(provided) = stand_ins(&shared, count, capabilities) else {
        settles(&shared, id, false);
        return;
    };
    let job = MirrorJob::Mirror {
        id,
        import_name,
        identity,
        provided,
    };
    hands_to_worker(&shared, job);
}

/// Registers and starts activating the mirror plugin of `id`, on the mirror worker.
fn registers_and_activates(
    shared: &Arc<Shared>,
    id: u64,
    import_name: &str,
    identity: &str,
    provided: Vec<(String, BoundDefinition)>,
) {
    let Some(plugin) = registers(shared, import_name, identity, provided) else {
        settles(shared, id, false);
        return;
    };
    shared.changed(|state| {
        if let Some(mirror) = state.mirrors.get_mut(&id) {
            mirror.plugin = Some(plugin);
        }
    });
    activates(shared, id, plugin);
}

pub(super) unsafe extern "C" fn on_withdrawn(context: *mut c_void, id: u64) {
    let shared = shared_arc(context);
    hands_to_worker(&shared, MirrorJob::Withdrawn(id));
}

/// Releases the mirror plugin of `id` and forgets the mirror once that release returned, on the mirror worker.
fn releases_and_forgets(shared: &Shared, id: u64) {
    let mut releasing = None;
    shared.changed(|state| {
        if let Some(mirror) = state.mirrors.get_mut(&id)
            && !mirror.released
        {
            mirror.released = true;
            releasing = mirror.plugin;
        }
    });
    if let Some(plugin) = releasing {
        let _ = shared.host.release(plugin).wait();
    }
    forgets(shared, id);
}

/// Forgets the mirror of `id` in the engine, once.
fn forgets(shared: &Shared, id: u64) {
    shared.changed(|state| {
        shared.with_wire(|wire| {
            // SAFETY: the mirror is the WITHDRAWN record's, forgotten once.
            unsafe { (wire.api().forget)(wire.engine, id) };
        });
        if let Some(mirror) = state.mirrors.get_mut(&id) {
            mirror.forgotten = true;
        }
    });
}

/// What the drain thread hands the mirror worker.
pub(super) enum MirrorJob {
    Mirror {
        id: u64,
        import_name: String,
        identity: String,
        provided: Vec<(String, BoundDefinition)>,
    },
    Withdrawn(u64),
}

/// Queues `job` for the mirror worker, or refuses its crossing when no worker is left to run it, as when none could be
/// started: the drain thread never blocks, so it never runs a mirror plugin's host work itself.
fn hands_to_worker(shared: &Arc<Shared>, job: MirrorJob) {
    let refused = match &*locked(&shared.mirror_jobs) {
        Some(jobs) => jobs.send(job).err().map(|refused| refused.0),
        None => Some(job),
    };
    if let Some(job) = refused {
        refuses(shared, job);
    }
}

/// Refuses the crossing of `job` with no host work: a mirror is reported refused, and a withdrawn one forgotten, its
/// plugin left to the run's end to release.
fn refuses(shared: &Arc<Shared>, job: MirrorJob) {
    shared.log.error(
        "A mirror plugin's crossing was refused: the thread mirror plugins run on has ended"
            .to_owned(),
    );
    match job {
        MirrorJob::Mirror { id, .. } => settles(shared, id, false),
        MirrorJob::Withdrawn(id) => forgets(shared, id),
    }
}

fn runs(shared: &Arc<Shared>, job: MirrorJob) {
    match job {
        MirrorJob::Mirror {
            id,
            import_name,
            identity,
            provided,
        } => registers_and_activates(shared, id, &import_name, &identity, provided),
        MirrorJob::Withdrawn(id) => releases_and_forgets(shared, id),
    }
}

/// The mirror worker: runs each job in the order the drain thread handed it until the crossing stops handing any.
pub(super) fn works(shared: &Arc<Shared>, jobs: Receiver<MirrorJob>) {
    for job in jobs {
        runs(shared, job);
    }
}

/// Releases every mirror plugin still registered and not released, a refused one among them, at the run's end.
pub(super) fn release_every(shared: &Shared) {
    let releasing: Vec<Handle> = {
        let mut state = locked(&shared.state);
        state
            .mirrors
            .values_mut()
            .filter(|mirror| !mirror.released)
            .filter_map(|mirror| {
                mirror.released = true;
                mirror.plugin
            })
            .collect()
    };
    for plugin in releasing {
        let _ = shared.host.release(plugin).wait();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::host::{Host, HostOptions, HostScheduler};

    pub(in crate::program::crossing) fn core_host() -> Host {
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("build")
            .join("native")
            .join(format!(
                "{}weivel_core{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ));
        let core = crate::core::CoreBinary::load(&library)
            .expect("the pinned core loads: run `cargo run -p native` first");
        Host::create(
            &core,
            HostOptions {
                scheduler: HostScheduler::NoClock,
                ..HostOptions::default()
            },
        )
        .expect("the host is made")
    }

    #[test]
    fn a_mirror_handed_to_a_dead_worker_is_refused_and_never_registered_on_the_drain_thread() {
        let shared = Shared::of_host(core_host());
        let (jobs, received) = std::sync::mpsc::channel();
        drop(received);
        *locked(&shared.mirror_jobs) = Some(jobs);
        shared.changed(|state| {
            state.mirrors.insert(
                7,
                Mirror {
                    connection: 1,
                    plugin: None,
                    settled: false,
                    forgotten: false,
                    released: false,
                },
            );
        });
        hands_to_worker(
            &shared,
            MirrorJob::Mirror {
                id: 7,
                import_name: "mirrored".to_owned(),
                identity: "the-peer".to_owned(),
                provided: Vec::new(),
            },
        );
        let state = locked(&shared.state);
        let mirror = &state.mirrors[&7];
        assert!(mirror.plugin.is_none(), "no mirror plugin was registered");
        assert!(mirror.settled, "the mirror was reported refused");
    }
}
