//! The standard's event bus bound in process: each plugin's `weivel.events` its bus makes, a listener handed in as a
//! Rust closure, delivery on the calling thread only, the declarations it refuses by, and a release, a close and a
//! forget each ending what a listener hears.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use weivel_rust::context::Object;
use weivel_rust::host::{CallStatus, Tree};
use weivel_rust::standard::{EventBus, Events, HeardEvent, PluginEvents, Standard};

use crate::standard;

fn texts(topics: &[&str]) -> Vec<String> {
    topics.iter().map(|topic| (*topic).to_owned()).collect()
}

fn bus_waking(woken: &Arc<AtomicUsize>, capacity: u32) -> (Standard, EventBus) {
    let standard = standard();
    let counted = woken.clone();
    let bus = standard
        .events()
        .bus(
            capacity,
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("the bus is made");
    (standard, bus)
}

fn events_of(opened: &PluginEvents) -> Events {
    let object: Object = Arc::new(opened.definition().clone());
    Events::of(&object).expect("the bus's definition is described")
}

fn heard_into(heard: &Arc<Mutex<Vec<HeardEvent>>>) -> impl Fn(&HeardEvent) + Send + Sync + 'static {
    let heard = heard.clone();
    move |event| heard.lock().unwrap().push(event.clone())
}

#[test]
fn a_published_event_is_heard_on_the_next_delivery_with_its_publisher() {
    let woken = Arc::new(AtomicUsize::new(0));
    let (_standard, bus) = bus_waking(&woken, 0);
    let beta = bus
        .open("beta", &texts(&["beta.said"]), &[])
        .expect("beta's events open");
    let alpha = bus
        .open("alpha", &[], &texts(&["beta.said"]))
        .expect("alpha's events open");
    let heard = Arc::new(Mutex::new(Vec::new()));
    let _subscription = events_of(&alpha)
        .subscribe("beta.said", heard_into(&heard))
        .expect("alpha subscribes");
    let payload = Tree::Record(vec![
        ("say".to_owned(), Tree::Text("hi".to_owned())),
        ("count".to_owned(), Tree::Number(2.0)),
    ]);
    events_of(&beta)
        .publish("beta.said", Some(&payload))
        .expect("beta publishes");
    assert!(
        heard.lock().unwrap().is_empty(),
        "nothing is heard before a delivery"
    );
    assert_eq!(
        woken.load(Ordering::SeqCst),
        1,
        "the queue filling from empty wakes the program"
    );
    bus.deliver().expect("the bus delivers");
    assert_eq!(
        *heard.lock().unwrap(),
        vec![HeardEvent {
            topic: "beta.said".to_owned(),
            publisher: "beta".to_owned(),
            payload: Some(payload),
            dropped: 0,
        }]
    );
}

#[test]
fn an_undeclared_publish_and_subscribe_are_refused() {
    let woken = Arc::new(AtomicUsize::new(0));
    let (_standard, bus) = bus_waking(&woken, 0);
    let alpha = bus.open("alpha", &[], &[]).expect("alpha's events open");
    let events = events_of(&alpha);
    let refused = events
        .publish("alpha.said", None)
        .expect_err("an undeclared publish is refused");
    assert_eq!(refused.status, CallStatus::Returned(3));
    assert!(events.subscribe("beta.said", |_| {}).is_err());
}

#[test]
fn a_full_queue_drops_its_oldest_and_counts_them() {
    let woken = Arc::new(AtomicUsize::new(0));
    let (_standard, bus) = bus_waking(&woken, 2);
    let alpha = bus
        .open("alpha", &texts(&["alpha.said"]), &texts(&["alpha.said"]))
        .expect("alpha's events open");
    let events = events_of(&alpha);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let _subscription = events
        .subscribe("alpha.said", heard_into(&heard))
        .expect("alpha subscribes");
    for number in 1..=3 {
        events
            .publish("alpha.said", Some(&Tree::Number(f64::from(number))))
            .expect("alpha publishes");
    }
    bus.deliver().expect("the bus delivers");
    let seen: Vec<(Option<Tree>, u64)> = heard
        .lock()
        .unwrap()
        .iter()
        .map(|event| (event.payload.clone(), event.dropped))
        .collect();
    assert_eq!(
        seen,
        vec![(Some(Tree::Number(2.0)), 1), (Some(Tree::Number(3.0)), 0)]
    );
}

#[test]
fn a_released_subscription_hears_nothing_more() {
    let woken = Arc::new(AtomicUsize::new(0));
    let (_standard, bus) = bus_waking(&woken, 0);
    let alpha = bus
        .open("alpha", &texts(&["alpha.said"]), &texts(&["alpha.said"]))
        .expect("alpha's events open");
    let events = events_of(&alpha);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let subscription = events
        .subscribe("alpha.said", heard_into(&heard))
        .expect("alpha subscribes");
    events.publish("alpha.said", None).expect("alpha publishes");
    subscription.release();
    bus.deliver().expect("the bus delivers");
    assert!(heard.lock().unwrap().is_empty());
}

#[test]
fn a_listener_releasing_its_own_subscription_is_heard_once() {
    let woken = Arc::new(AtomicUsize::new(0));
    let (_standard, bus) = bus_waking(&woken, 0);
    let alpha = bus
        .open("alpha", &texts(&["alpha.said"]), &texts(&["alpha.said"]))
        .expect("alpha's events open");
    let events = events_of(&alpha);
    let held = Arc::new(Mutex::new(None));
    let hearings = Arc::new(AtomicUsize::new(0));
    let (releasing, counted) = (held.clone(), hearings.clone());
    let subscription = events
        .subscribe("alpha.said", move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            let taken = releasing.lock().unwrap().take();
            drop(taken);
        })
        .expect("alpha subscribes");
    *held.lock().unwrap() = Some(subscription);
    events.publish("alpha.said", None).expect("alpha publishes");
    events.publish("alpha.said", None).expect("alpha publishes");
    bus.deliver().expect("the bus delivers");
    bus.deliver().expect("the bus delivers");
    assert_eq!(hearings.load(Ordering::SeqCst), 1);
}

#[test]
fn closed_events_hear_nothing_and_refuse_and_forgotten_ones_refuse_every_call() {
    let woken = Arc::new(AtomicUsize::new(0));
    let (_standard, bus) = bus_waking(&woken, 0);
    let alpha = bus
        .open("alpha", &texts(&["alpha.said"]), &texts(&["alpha.said"]))
        .expect("alpha's events open");
    let events = events_of(&alpha);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let subscription = events
        .subscribe("alpha.said", heard_into(&heard))
        .expect("alpha subscribes");
    events.publish("alpha.said", None).expect("alpha publishes");
    bus.close(&alpha).expect("the bus closes alpha's events");
    bus.deliver().expect("the bus delivers");
    assert!(heard.lock().unwrap().is_empty());
    assert!(events.publish("alpha.said", None).is_err());
    bus.forget(alpha).expect("the bus forgets alpha's events");
    let late = events
        .publish("alpha.said", None)
        .expect_err("a call after the forget is refused");
    assert!(late.is_callers_mistake(), "{late}");
    drop(subscription);
}
