//! `stub-host.relay` as the kit's `docs/vectors/layer/host.md` says every language's plugin answers it: a provider
//! made of `Methods` by operation name, served across HOST_NATIVE, and the steps a consuming plugin makes through the
//! first implementation it reaches.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use weivel_rust::context::Context;
use weivel_rust::host::{
    BoundDefinition, DescribedAnswer, DescribedCallError, DescribedHandle, Inputs, MethodResult,
    Methods, Tree, Value,
};
use weivel_rust::standard::Json;

pub const RELAY_ID: &str = "stub-host.relay";
const WAIT_BOUND: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(10);

/// One `wait` in flight.
struct Waiting {
    cancelled: bool,
    ended: bool,
}

/// One run `count` answered: its end and the next count.
struct CountRun {
    from: u64,
    to: u64,
    next: u64,
}

#[derive(Default)]
struct RelayState {
    waits: BTreeMap<u64, Waiting>,
    runs: BTreeMap<u64, CountRun>,
    next_run: u64,
    stopped: bool,
}

/// The relay a providing plugin provides; `info` writes a line through its `weivel.log`.
pub struct Relay {
    name: String,
    info: Box<dyn Fn(&str) + Send + Sync>,
    state: Mutex<RelayState>,
    changed: Condvar,
}

fn number_in(arguments: Option<&Tree>, key: &str) -> u64 {
    match arguments {
        Some(Tree::Record(members)) => members
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| match value {
                Tree::Number(number) => Some(*number as u64),
                _ => None,
            })
            .unwrap_or(0),
        _ => 0,
    }
}

fn text_in(arguments: Option<&Tree>, key: &str) -> String {
    match arguments {
        Some(Tree::Record(members)) => members
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| match value {
                Tree::Text(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn record(members: Vec<(&str, Tree)>) -> MethodResult {
    Ok(Some(Tree::Record(
        members
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )))
}

fn count_of(value: u64) -> Tree {
    Tree::Number(value as f64)
}

impl Relay {
    pub fn new(name: String, info: impl Fn(&str) + Send + Sync + 'static) -> Arc<Relay> {
        Arc::new(Relay {
            name,
            info: Box::new(info),
            state: Mutex::new(RelayState {
                next_run: 1,
                ..RelayState::default()
            }),
            changed: Condvar::new(),
        })
    }

    fn state(&self) -> MutexGuard<'_, RelayState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Its operations by name, each a method.
    pub fn methods(self: &Arc<Relay>) -> Methods {
        let (greeting, counting, reading, releasing) =
            (self.clone(), self.clone(), self.clone(), self.clone());
        let (waiting, cancelling) = (self.clone(), self.clone());
        Methods::new()
            .with("greet", move |arguments| greeting.greet(arguments))
            .with("count", move |arguments| counting.count(arguments))
            .with("next", move |arguments| reading.next(arguments))
            .with("release_run", move |arguments| {
                releasing.release_run(arguments)
            })
            .with("wait", move |arguments| waiting.wait(arguments))
            .with("cancel", move |arguments| cancelling.cancel(arguments))
    }

    fn greet(&self, arguments: Option<&Tree>) -> MethodResult {
        let name = text_in(arguments, "name");
        if name.is_empty() {
            return Err(format!("{} greets no one nameless", self.name));
        }
        let text = format!("hello {name} from {}", self.name);
        record(vec![(
            "greeting",
            Tree::Record(vec![("text".to_owned(), Tree::Text(text))]),
        )])
    }

    fn count(&self, arguments: Option<&Tree>) -> MethodResult {
        let (from, to) = (number_in(arguments, "from"), number_in(arguments, "to"));
        let mut state = self.state();
        let run = state.next_run;
        state.next_run += 1;
        state.runs.insert(
            run,
            CountRun {
                from,
                to,
                next: from,
            },
        );
        record(vec![("run", count_of(run))])
    }

    fn next(&self, arguments: Option<&Tree>) -> MethodResult {
        let mut state = self.state();
        let run = state
            .runs
            .get_mut(&number_in(arguments, "run"))
            .ok_or("no such run")?;
        if run.next < run.to {
            run.next += 1;
            return record(vec![
                ("value", count_of(run.next - 1)),
                ("ended", count_of(0)),
            ]);
        }
        record(vec![("value", count_of(0)), ("ended", count_of(1))])
    }

    fn release_run(&self, arguments: Option<&Tree>) -> MethodResult {
        let released = self.state().runs.remove(&number_in(arguments, "run"));
        if let Some(run) = released {
            (self.info)(&format!("released run {} {}", run.from, run.to));
        }
        Ok(None)
    }

    fn wait(&self, arguments: Option<&Tree>) -> MethodResult {
        let ticket = number_in(arguments, "ticket");
        self.state().waits.insert(
            ticket,
            Waiting {
                cancelled: false,
                ended: false,
            },
        );
        (self.info)(&format!("waiting {ticket}"));
        let deadline = Instant::now() + WAIT_BOUND;
        let mut state = self.state();
        let detail = loop {
            if state
                .waits
                .get(&ticket)
                .is_some_and(|waiting| waiting.cancelled)
            {
                break format!("ticket {ticket} was cancelled");
            }
            if state.stopped {
                break "the provider stopped".to_owned();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break format!("ticket {ticket} was never cancelled");
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        };
        if let Some(waiting) = state.waits.get_mut(&ticket) {
            waiting.ended = true;
        }
        self.changed.notify_all();
        Err(detail)
    }

    fn cancel(&self, arguments: Option<&Tree>) -> MethodResult {
        let ticket = number_in(arguments, "ticket");
        let mut state = self.state();
        let Some(waiting) = state
            .waits
            .get_mut(&ticket)
            .filter(|waiting| !waiting.ended)
        else {
            return record(vec![("cancelled", count_of(0))]);
        };
        waiting.cancelled = true;
        self.changed.notify_all();
        while state
            .waits
            .get(&ticket)
            .is_some_and(|waiting| !waiting.ended)
        {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        state.waits.remove(&ticket);
        drop(state);
        (self.info)(&format!("cancelled {ticket}"));
        record(vec![("cancelled", count_of(1))])
    }

    /// Ends every wait in flight, as the plugin's deactivation does.
    pub fn stop(&self) {
        self.state().stopped = true;
        self.changed.notify_all();
    }
}

/// The first implementation of the relay `context` reaches.
fn relay_reached(context: &Context) -> Option<BoundDefinition> {
    relay_reached_as(context, RELAY_ID)
}

/// The first implementation of `capability`, a capability of the relay's contract, `context` reaches.
fn relay_reached_as(context: &Context, capability: &str) -> Option<BoundDefinition> {
    context
        .implementations(capability)
        .ok()?
        .into_iter()
        .find_map(|object| object.downcast_ref::<BoundDefinition>().cloned())
}

fn refusal_detail(refused: &DescribedCallError) -> String {
    refused.detail.clone().unwrap_or_default()
}

fn greet(relay: &BoundDefinition, name: &str) -> String {
    let inputs = Inputs::from([("name".to_owned(), Value::Text(Some(name.to_owned())))]);
    match relay.call("greet", &inputs) {
        Ok(DescribedAnswer::Answered(answers)) => match answers.values().get("greeting") {
            Some(Value::Struct(greeting)) => match greeting.get("text") {
                Some(Value::Text(Some(text))) => format!("greeted {text}"),
                _ => "greeted (nothing)".to_owned(),
            },
            _ => "greeted (nothing)".to_owned(),
        },
        Ok(DescribedAnswer::None) => "greet status-none".to_owned(),
        Err(refused) => format!("refused greet {}", refusal_detail(&refused)),
    }
}

/// Counts from `from` to `to`, reading `read` counts or to the end, and keeps the run in `kept` unless it read the
/// end.
fn count(
    relay: &BoundDefinition,
    words: &BTreeMap<String, Json>,
    kept: &Mutex<Vec<DescribedHandle>>,
) -> String {
    let number = |key: &str| words.get(key).and_then(Json::as_number);
    let inputs = Inputs::from([
        (
            "from".to_owned(),
            Value::U64(number("from").unwrap_or(0.0) as u64),
        ),
        (
            "to".to_owned(),
            Value::U64(number("to").unwrap_or(0.0) as u64),
        ),
    ]);
    let run = match relay.call("count", &inputs) {
        Ok(DescribedAnswer::Answered(answers)) => match answers.values().get("run") {
            Some(Value::Handle(run)) => run.clone(),
            _ => return "refused count".to_owned(),
        },
        _ => return "refused count".to_owned(),
    };
    let read = number("read").map(|read| read as u64);
    let mut line = "counted".to_owned();
    let mut ended = false;
    let mut done = 0;
    while read.is_none_or(|read| done < read) && !ended {
        let inputs = Inputs::from([("run".to_owned(), Value::Handle(run.clone()))]);
        let Ok(DescribedAnswer::Answered(answers)) = relay.call("next", &inputs) else {
            break;
        };
        ended = matches!(answers.values().get("ended"), Some(Value::U32(1)));
        match answers.values().get("value") {
            Some(Value::U64(value)) if !ended => line.push_str(&format!(" {value}")),
            _ => line.push_str(" end"),
        }
        done += 1;
    }
    if ended {
        run.release();
    } else {
        kept.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(run);
    }
    line
}

fn wait(relay: &BoundDefinition, ticket: u64, detail_shown: bool) -> String {
    let inputs = Inputs::from([("ticket".to_owned(), Value::U64(ticket))]);
    match relay.call("wait", &inputs) {
        Ok(_) => format!("waited {ticket} ok"),
        Err(refused) => {
            let detail = refusal_detail(&refused);
            match (detail_shown, detail.is_empty()) {
                (true, true) => format!("waited {ticket} refused"),
                (true, false) => format!("waited {ticket} refused: {detail}"),
                (false, true) => format!("waited {ticket} refused no-detail"),
                (false, false) => format!("waited {ticket} refused detail"),
            }
        }
    }
}

fn cancels(relay: &BoundDefinition, ticket: u64) -> bool {
    let deadline = Instant::now() + WAIT_BOUND;
    let inputs = Inputs::from([("ticket".to_owned(), Value::U64(ticket))]);
    while Instant::now() < deadline {
        if let Ok(DescribedAnswer::Answered(answers)) = relay.call("cancel", &inputs)
            && matches!(answers.values().get("cancelled"), Some(Value::U32(1)))
        {
            return true;
        }
        std::thread::sleep(POLL);
    }
    false
}

fn wait_and_cancel(relay: &BoundDefinition, ticket: u64) -> Vec<String> {
    let cancelling = relay.clone();
    let canceller = std::thread::spawn(move || cancels(&cancelling, ticket));
    let waited = wait(relay, ticket, true);
    let reached = canceller.join().unwrap_or(false);
    let reached = if reached {
        "cancel reached"
    } else {
        "cancel never reached"
    };
    vec![waited, format!("{reached} {ticket}")]
}

fn await_withdrawn(context: &Context) -> String {
    let deadline = Instant::now() + WAIT_BOUND;
    while Instant::now() < deadline {
        if relay_reached(context).is_none() {
            return "relay withdrawn".to_owned();
        }
        std::thread::sleep(POLL);
    }
    "relay still provided".to_owned()
}

/// Makes the relay step `step` through the first relay `context` reaches, answering the lines it writes; `None` for
/// a step that is no relay step.
pub fn relay_step(
    context: &Context,
    step: &BTreeMap<String, Json>,
    kept: &Mutex<Vec<DescribedHandle>>,
) -> Option<Vec<String>> {
    if step.contains_key("awaitWithdrawn") {
        return Some(vec![await_withdrawn(context)]);
    }
    if let Some(Json::Object(greeting)) = step.get("greetAs") {
        let capability = greeting.get("capability").and_then(Json::as_text);
        let name = greeting.get("name").and_then(Json::as_text);
        return Some(vec![
            match relay_reached_as(context, capability.unwrap_or_default()) {
                Some(relay) => greet(&relay, name.unwrap_or_default()),
                None => "relay absent".to_owned(),
            },
        ]);
    }
    let (kind, value) = ["greet", "count", "wait", "waitForTheEnd", "waitAndCancel"]
        .iter()
        .find_map(|kind| step.get(*kind).map(|value| (*kind, value)))?;
    let Some(relay) = relay_reached(context) else {
        return Some(vec!["relay absent".to_owned()]);
    };
    let ticket = value.as_number().unwrap_or(0.0) as u64;
    Some(match kind {
        "greet" => vec![greet(&relay, value.as_text().unwrap_or_default())],
        "count" => vec![count(
            &relay,
            value.as_object().unwrap_or(&BTreeMap::new()),
            kept,
        )],
        "wait" => vec![wait(&relay, ticket, true)],
        "waitForTheEnd" => vec![wait(&relay, ticket, false)],
        _ => wait_and_cancel(&relay, ticket),
    })
}
