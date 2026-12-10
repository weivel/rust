//! The run's one event bus: each plugin's own `weivel.events`, made when its manifest declares any event and offered to
//! that plugin alone, and the deliveries the program makes on its own thread at the points `weivel/host.h` names.

use std::sync::{Arc, Mutex, MutexGuard};

use super::options::ProgramLog;
use super::stop::StopRequest;
use crate::context::Object;
use crate::core::{Handle, LedgerRow};
use crate::host::{Host, PluginOffer};
use crate::standard::{EventBus, PluginEvents, Standard};

/// One plugin's events while the run holds them, and their offer to it until withdrawn.
pub(super) struct OpenedEvents {
    events: PluginEvents,
    offer: Option<PluginOffer>,
}

pub(super) struct RunEvents {
    host: Host,
    id: String,
    log: ProgramLog,
    bus: Mutex<Option<Arc<EventBus>>>,
}

fn declares_events(row: &LedgerRow) -> bool {
    !row.events_published.is_empty() || !row.events_subscribed.is_empty()
}

impl RunEvents {
    /// Makes the run's bus, its queues holding `queue_capacity` events, waking `stop` when a queue fills from empty.
    pub(super) fn new(
        host: Host,
        standard: &Standard,
        queue_capacity: u32,
        stop: &StopRequest,
        log: ProgramLog,
    ) -> Result<RunEvents, String> {
        stop.forget_events_waiting();
        let woken = stop.clone();
        let bus = standard
            .events()
            .bus(queue_capacity, Arc::new(move || woken.wake_for_events()))
            .map_err(|refused| {
                format!(
                    "the event bus could not be made for a queue capacity of {queue_capacity}: {refused}"
                )
            })?;
        Ok(RunEvents {
            host,
            id: standard.service_ids().events.clone(),
            log,
            bus: Mutex::new(Some(Arc::new(bus))),
        })
    }

    fn held(&self) -> MutexGuard<'_, Option<Arc<EventBus>>> {
        self.bus
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn bus(&self) -> Option<Arc<EventBus>> {
        self.held().clone()
    }

    /// Makes `plugin` its own events when its manifest declares any event, as the core registered it, and offers them
    /// to it alone; none when it declares none, or why they could not be made or offered.
    pub(super) fn open(&self, plugin: Handle) -> Result<Option<OpenedEvents>, String> {
        let row = self
            .host
            .ledger()
            .ok()
            .and_then(|rows| rows.into_iter().find(|row| row.plugin == plugin))
            .ok_or("its declared events could not be read")?;
        if !declares_events(&row) {
            return Ok(None);
        }
        let bus = self.bus().ok_or("the run's event bus has ended")?;
        let events = bus
            .open(&row.identity, &row.events_published, &row.events_subscribed)
            .map_err(|refused| format!("its events could not be opened: {refused}"))?;
        let object: Object = Arc::new(events.definition().clone());
        match self.host.offer_to_plugin(plugin, &self.id, object) {
            Ok(offer) => Ok(Some(OpenedEvents {
                events,
                offer: Some(offer),
            })),
            Err(answer) => {
                self.log_failure("forgotten", bus.forget(events).err());
                Err(format!("its events could not be offered to it: {answer}"))
            }
        }
    }

    fn withdraw(&self, opened: &mut OpenedEvents) {
        if let Some(offer) = opened.offer.take()
            && let Err(answer) = offer.withdraw()
        {
            self.log.error(format!(
                "The events of a plugin could not be withdrawn: {answer}"
            ));
        }
    }

    fn log_failure(&self, what: &str, failure: Option<crate::standard::EventBusRefused>) {
        if let Some(refused) = failure {
            self.log.error(format!(
                "The events of a plugin could not be {what}: {refused}"
            ));
        }
    }

    /// Withdraws a plugin's events and closes them, so its subscriptions hear nothing more, as for a plugin whose
    /// activation was not ACTIVATED; the definition stays valid, a late call refused, until [`RunEvents::forget`].
    pub(super) fn close(&self, opened: &mut OpenedEvents) {
        self.withdraw(opened);
        if let Some(bus) = self.bus() {
            self.log_failure("closed", bus.close(&opened.events).err());
        }
    }

    /// Withdraws a plugin's events if they are still offered and forgets them, once the plugin was deactivated.
    pub(super) fn forget(&self, mut opened: OpenedEvents) {
        self.withdraw(&mut opened);
        if let Some(bus) = self.bus() {
            self.log_failure("forgotten", bus.forget(opened.events).err());
        }
    }

    /// Delivers on the calling thread, the run's, what the bus holds.
    pub(super) fn deliver(&self) {
        if let Some(bus) = self.bus()
            && let Err(refused) = bus.deliver()
        {
            self.log
                .error(format!("The events could not be delivered: {refused}"));
        }
    }

    /// Destroys the bus, once every plugin's events were forgotten.
    pub(super) fn end(&self) {
        let ended = self.held().take();
        drop(ended);
    }
}
