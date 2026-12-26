//! What a `host` vector's plugin does, realised from the vector's words: the steps of its activation, the actions it
//! offers, the methods of the services it provides and the operations of the capabilities it implements, each through
//! the services the program offers it, bound by their descriptions, as the kit's `docs/vectors/layer/host.md` says.
//! The words are read in the order the vector writes them, so a payload's record keeps its members' order.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use weivel_rust::conformance::{HOST_VECTOR_BOUND, PLUGIN_WORDS_DIRECTORY, run_pointer_file};
use weivel_rust::context::Context;
use weivel_rust::core::Answer;
use weivel_rust::host::{
    BoundDefinition, DescribedAnswer, DescribedHandle, Inputs, MethodResult, Methods, Tree, Value,
};
use weivel_rust::standard::{
    Config, Events, HeardEvent, Json, Log, LogLevel, Setting, StandardJson, Subscription,
};

use crate::mirror::{
    MIRRORING_ID, SUBSCRIPTIONS_ID, WALKING_ID, mirror_methods, mirror_step, subscriptions_methods,
    walker_methods,
};
use crate::payload_json::payload_json;
use crate::relay::{RELAY_ID, Relay, relay_step};
use crate::wire_probe::wire_probe_activation;

const POLL: Duration = Duration::from_millis(5);

type Words = BTreeMap<String, Json>;

/// One `subscribe` step's subscription, kept under its topic until a `release` step or the plugin's deactivation ends
/// it.
struct Listening {
    topic: String,
    subscription: Option<Subscription>,
}

/// One plugin of a run: its context, the run's directory, its words, in the order the vector writes them too, and the
/// subscriptions its steps made.
pub struct Run {
    context: Context,
    directory: PathBuf,
    words: Words,
    words_in_order: Tree,
    listenings: Mutex<Vec<Listening>>,
    relays: Mutex<Vec<Arc<Relay>>>,
    kept: Mutex<Vec<DescribedHandle>>,
}

fn json_of(tree: &Tree) -> Json {
    match tree {
        Tree::Null | Tree::Definition(_) => Json::Null,
        Tree::Boolean(flag) => Json::Bool(*flag),
        Tree::Number(number) => Json::Number(*number),
        Tree::Text(text) => Json::Text(text.clone()),
        Tree::List(items) => Json::Array(items.iter().map(json_of).collect()),
        Tree::Record(members) => Json::Object(
            members
                .iter()
                .map(|(key, value)| (key.clone(), json_of(value)))
                .collect(),
        ),
    }
}

fn tree_member<'a>(tree: &'a Tree, key: &str) -> Option<&'a Tree> {
    match tree {
        Tree::Record(members) => members
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn tree_items(tree: Option<&Tree>) -> Vec<Tree> {
    match tree {
        Some(Tree::List(items)) => items.clone(),
        _ => Vec::new(),
    }
}

fn tree_records(tree: Option<&Tree>) -> Vec<(String, Tree)> {
    match tree {
        Some(Tree::Record(members)) => members.clone(),
        _ => Vec::new(),
    }
}

fn setting_of(json: &Json) -> Result<Setting, String> {
    match json {
        Json::Text(text) => Ok(Setting::Text(text.clone())),
        Json::Number(number) => Ok(Setting::Number(*number)),
        Json::Bool(flag) => Ok(Setting::Boolean(*flag)),
        other => Err(format!("{other:?} is no setting")),
    }
}

fn setting_text(setting: Option<Setting>) -> String {
    match setting {
        None => "none".to_owned(),
        Some(Setting::Text(text)) => text,
        Some(Setting::Number(number)) => number.to_string(),
        Some(Setting::Boolean(flag)) => flag.to_string(),
    }
}

fn named(json: Option<&Json>) -> Vec<(String, Words)> {
    json.and_then(Json::as_object)
        .map(|members| {
            members
                .iter()
                .filter_map(|(name, value)| {
                    value.as_object().map(|words| (name.clone(), words.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Run {
    /// The run of `context`'s plugin, its words read from the run the pointer file names.
    pub fn of(context: &Context) -> Result<Run, String> {
        let pointer = std::fs::read_to_string(run_pointer_file())
            .map_err(|error| format!("the run pointer file could not be read: {error}"))?;
        let mut lines = pointer.lines();
        let Some(standard) = lines.next() else {
            return Err("the run pointer file names no standard and no run".to_owned());
        };
        let json = StandardJson::load(standard)
            .map_err(|failure| format!("the standard did not load: {failure}"))?;
        let name = &context.manifest().import_name;
        let words_of = |directory: &str| {
            PathBuf::from(directory)
                .join(PLUGIN_WORDS_DIRECTORY)
                .join(format!("{name}.json"))
        };
        let directory = lines
            .find(|directory| words_of(directory).is_file())
            .ok_or_else(|| format!("no run the pointer file names holds the words of {name}"))?;
        let path = words_of(directory);
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("{} could not be read: {error}", path.display()))?;
        let words_in_order = json
            .parse_in_order(&bytes)
            .map_err(|refusal| format!("{}: {refusal}", path.display()))?;
        let words = json_of(&words_in_order)
            .as_object()
            .cloned()
            .ok_or_else(|| format!("{} holds no object", path.display()))?;
        Ok(Run {
            context: context.clone(),
            directory: PathBuf::from(directory),
            words,
            words_in_order,
            listenings: Mutex::new(Vec::new()),
            relays: Mutex::new(Vec::new()),
            kept: Mutex::new(Vec::new()),
        })
    }

    /// Runs the activation's steps in order.
    pub fn activate(self: &Arc<Run>) -> Result<(), String> {
        if self.words.get("relay").and_then(Json::as_text) == Some("provides") {
            self.provide_relay(RELAY_ID, self.plugin_name())?;
            if let Some(capability) = self.words.get("relayAlsoAs").and_then(Json::as_text) {
                self.provide_relay(
                    capability,
                    format!("{} as {capability}", self.plugin_name()),
                )?;
            }
        }
        if self.words.get("subscriptions").and_then(Json::as_text) == Some("provides") {
            let run = Arc::downgrade(self);
            let told = move |line: &str| {
                if let Some(run) = run.upgrade() {
                    let _ = run.info(line);
                }
            };
            self.context
                .provide(SUBSCRIPTIONS_ID, Arc::new(subscriptions_methods(told)))
                .map_err(|answer| format!("{SUBSCRIPTIONS_ID} was not provided: {answer}"))?;
        }
        if self.words.get("mirrors").and_then(Json::as_text) == Some("provides") {
            self.provide_mirrors()?;
        }
        if let Some(line) = wire_probe_activation(&self.context, &self.words)? {
            self.info(&line)?;
        }
        tree_items(tree_member(&self.words_in_order, "activate"))
            .iter()
            .try_for_each(|step| self.step(step))
    }

    /// Provides a relay named `name` as `capability`.
    fn provide_relay(&self, capability: &str, name: String) -> Result<(), String> {
        let context = self.context.clone();
        let relay = Relay::new(name, move |line| {
            if let Some(log) = context
                .get("weivel.log")
                .ok()
                .and_then(|object| Log::of(&object))
            {
                let _ = log.write(LogLevel::Info, line, None);
            }
        });
        self.context
            .provide(capability, Arc::new(relay.methods()))
            .map_err(|answer| format!("the relay was not provided: {answer}"))?;
        self.relays
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(relay);
        Ok(())
    }

    /// The `described` library's own mirror, for a plugin that consumes it.
    fn librarys_mirror(&self) -> Option<BoundDefinition> {
        let object = self.context.get("described-mirror").ok()?;
        object.downcast_ref::<BoundDefinition>().cloned()
    }

    /// Provides the `described` library's mirror and walker.
    fn provide_mirrors(&self) -> Result<(), String> {
        for (capability, methods) in [
            (MIRRORING_ID, mirror_methods(self.librarys_mirror())),
            (WALKING_ID, walker_methods()),
        ] {
            self.context
                .provide(capability, Arc::new(methods))
                .map_err(|answer| format!("{capability} was not provided: {answer}"))?;
        }
        Ok(())
    }

    /// Ends every wait in flight in the relays it provides, as its deactivation does.
    pub fn stop_relay(&self) {
        for relay in self
            .relays
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
        {
            relay.stop();
        }
    }

    /// Releases every subscription its steps made and still hold, as its deactivation does.
    pub fn release_subscriptions(&self) {
        let released: Vec<Listening> = std::mem::take(&mut *self.listenings());
        drop(released);
    }

    fn listenings(&self) -> MutexGuard<'_, Vec<Listening>> {
        self.listenings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Each service the plugin provides, with its methods.
    pub fn provided(self: &Arc<Run>) -> Vec<(String, Methods)> {
        tree_records(tree_member(&self.words_in_order, "provides"))
            .into_iter()
            .map(|(id, methods)| (id, self.methods_of(&methods)))
            .collect()
    }

    /// The actions the plugin's entry offers.
    pub fn actions(self: &Arc<Run>) -> Methods {
        match tree_member(&self.words_in_order, "actions") {
            Some(actions) => self.methods_of(actions),
            None => Methods::new(),
        }
    }

    fn methods_of(self: &Arc<Run>, methods: &Tree) -> Methods {
        tree_records(Some(methods))
            .into_iter()
            .fold(Methods::new(), |offered, (name, action)| {
                let run = self.clone();
                offered.with(name, move |arguments| run.act(&action, arguments))
            })
    }

    fn act(self: &Arc<Run>, action_in_order: &Tree, arguments: Option<&Tree>) -> MethodResult {
        for step in tree_items(tree_member(action_in_order, "steps")) {
            self.step(&step)?;
        }
        let action = json_of(action_in_order)
            .as_object()
            .cloned()
            .unwrap_or_default();
        if action.contains_key("echo") {
            return Ok(arguments.cloned());
        }
        if let Some(answer) = tree_member(action_in_order, "answer") {
            return Ok(Some(answer.clone()));
        }
        if let Some(thrown) = action.get("throw") {
            return Err(thrown.as_text().unwrap_or_default().into());
        }
        Ok(None)
    }

    fn log(&self) -> Result<Log, String> {
        let object = self
            .context
            .get("weivel.log")
            .map_err(|answer| format!("weivel.log answered nothing: {answer}"))?;
        Log::of(&object).ok_or_else(|| "weivel.log is no described definition".to_owned())
    }

    fn info(&self, message: &str) -> Result<(), String> {
        self.log()?
            .write(LogLevel::Info, message, None)
            .map_err(|refused| refused.to_string())
    }

    fn config(&self) -> Result<Config, String> {
        let object = self
            .context
            .get("weivel.config")
            .map_err(|answer| format!("weivel.config answered nothing: {answer}"))?;
        Config::of(&object).ok_or_else(|| "weivel.config is no described definition".to_owned())
    }

    fn step(self: &Arc<Run>, step_in_order: &Tree) -> Result<(), String> {
        let step = json_of(step_in_order)
            .as_object()
            .cloned()
            .unwrap_or_default();
        if step.contains_key("subscribe") {
            return self.subscribe(&step, step_in_order);
        }
        if let Some(publish) = tree_member(step_in_order, "publish") {
            return self.publish(publish);
        }
        if let Some(Json::Text(topic)) = step.get("release") {
            return self.release(topic);
        }
        self.plain_step(&step)
    }

    fn plain_step(&self, step: &Words) -> Result<(), String> {
        if let Some(lines) = relay_step(&self.context, step, &self.kept) {
            return lines.iter().try_for_each(|line| self.info(line));
        }
        if let Some(line) = mirror_step(&self.context, step) {
            return self.info(&line);
        }
        let text = |key: &str| {
            step.get(key)
                .and_then(Json::as_text)
                .unwrap_or_default()
                .to_owned()
        };
        if step.contains_key("log") {
            self.info(&text("log"))
        } else if step.contains_key("logSetting") {
            let key = text("logSetting");
            let setting = self
                .config()?
                .get(&key)
                .map_err(|refused| refused.to_string())?;
            self.info(&format!("{key}={}", setting_text(setting)))
        } else if step.contains_key("set") {
            let setting = setting_of(step.get("to").unwrap_or(&Json::Null))?;
            self.config()?
                .set(&text("set"), &setting)
                .map_err(|refused| refused.to_string())
        } else if step.contains_key("absent") {
            match self.context.get(&text("absent")) {
                Err(Answer::Absent) => Ok(()),
                Ok(_) => Err(format!("{} answered this plugin something", text("absent"))),
                Err(other) => Err(format!("{} was refused: {other}", text("absent"))),
            }
        } else if step.contains_key("waitFor") {
            self.wait_for(&text("waitFor"))
        } else if let Some(millis) = step.get("pause").and_then(Json::as_number) {
            std::thread::sleep(Duration::from_millis(millis as u64));
            Ok(())
        } else if step.contains_key("provide") {
            self.provide(&text("provide"))
        } else if step.contains_key("callScoped") {
            self.call_scoped(&text("callScoped"))
        } else {
            Err(text("throw"))
        }
    }

    fn plugin_name(&self) -> String {
        self.context.manifest().import_name.clone()
    }

    fn events(&self) -> Result<Events, String> {
        let object = self
            .context
            .get("weivel.events")
            .map_err(|answer| format!("weivel.events answered nothing: {answer}"))?;
        Events::of(&object).ok_or_else(|| "weivel.events is no described definition".to_owned())
    }

    fn refused(&self, operation: &str, topic: &str) -> Result<(), String> {
        self.info(&format!(
            "refused {operation} {} {topic}",
            self.plugin_name()
        ))
    }

    /// Subscribes to the step's topic: what the listener hears is written unless it is quiet, then its `onHear` steps
    /// run.
    fn subscribe(self: &Arc<Run>, step: &Words, step_in_order: &Tree) -> Result<(), String> {
        let events = self.events()?;
        let topic = step
            .get("subscribe")
            .and_then(Json::as_text)
            .unwrap_or_default()
            .to_owned();
        let quiet = step.get("quiet").and_then(Json::as_bool) == Some(true);
        let on_hear = tree_items(tree_member(step_in_order, "onHear"));
        let run: Weak<Run> = Arc::downgrade(self);
        let subscribed = events.subscribe(&topic, move |event| {
            if let Some(run) = run.upgrade() {
                let _ = run.hear(event, quiet, &on_hear);
            }
        });
        match subscribed {
            Ok(subscription) => {
                self.listenings().push(Listening {
                    topic,
                    subscription: Some(subscription),
                });
                Ok(())
            }
            Err(_) => self.refused("subscribe", &topic),
        }
    }

    fn hear(
        self: &Arc<Run>,
        event: &HeardEvent,
        quiet: bool,
        on_hear: &[Tree],
    ) -> Result<(), String> {
        if !quiet {
            let payload = match &event.payload {
                Some(payload) => payload_json(payload),
                None => "none".to_owned(),
            };
            self.info(&format!(
                "heard {} {} from {} {payload} dropped {}",
                self.plugin_name(),
                event.topic,
                event.publisher,
                event.dropped
            ))?;
        }
        on_hear.iter().try_for_each(|step| self.step(step))
    }

    /// Publishes the step's payload `times` times, stopping at the first refusal, which it writes.
    fn publish(&self, publish: &Tree) -> Result<(), String> {
        let events = self.events()?;
        let topic = match tree_member(publish, "topic") {
            Some(Tree::Text(topic)) => topic.clone(),
            _ => String::new(),
        };
        let times = match tree_member(publish, "times") {
            Some(Tree::Number(times)) => *times as u64,
            _ => 1,
        };
        let payload = tree_member(publish, "payload");
        for _ in 0..times {
            if events.publish(&topic, payload).is_err() {
                return self.refused("publish", &topic);
            }
        }
        Ok(())
    }

    /// Releases the earliest subscription to `topic` still held, outside the lock, since a release waits for its
    /// listener while another thread hears it.
    fn release(&self, topic: &str) -> Result<(), String> {
        self.events()?;
        let released = self
            .listenings()
            .iter_mut()
            .find(|listening| listening.topic == topic && listening.subscription.is_some())
            .and_then(|listening| listening.subscription.take());
        match released {
            Some(subscription) => {
                subscription.release();
                Ok(())
            }
            None => self.refused("release", topic),
        }
    }

    fn wait_for(&self, file_name: &str) -> Result<(), String> {
        let path = self.directory.join(file_name);
        let started = Instant::now();
        while !path.exists() {
            if started.elapsed() > HOST_VECTOR_BOUND {
                return Err(format!(
                    "{file_name} did not appear within {HOST_VECTOR_BOUND:?}"
                ));
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    /// Calls `plugin_name` of the definition the plugin gets under `id`, writing what it answered, or that the get
    /// answered nothing.
    fn call_scoped(&self, id: &str) -> Result<(), String> {
        let object = match self.context.get(id) {
            Ok(object) => object,
            Err(Answer::Absent) => return self.info(&format!("{id} absent")),
            Err(other) => return Err(format!("{id} was refused: {other}")),
        };
        let bound = object
            .downcast_ref::<BoundDefinition>()
            .ok_or_else(|| format!("{id} is no described definition"))?;
        let answered = bound
            .call("plugin_name", &Inputs::new())
            .map_err(|refused| refused.to_string())?;
        let name = match answered {
            DescribedAnswer::Answered(answers) => match answers.values().get("name") {
                Some(Value::Text(Some(name))) => name.clone(),
                other => return Err(format!("{id} answered {other:?} for a name")),
            },
            DescribedAnswer::None => return Err(format!("{id} answered no name")),
        };
        self.info(&format!("{id} answered {name}"))
    }

    /// Provides the implementation of `id` its `implements` names, writing how the provide came out; it never fails.
    fn provide(&self, id: &str) -> Result<(), String> {
        let operations = named(self.words.get("implements"))
            .into_iter()
            .find(|(implemented, _)| implemented == id)
            .map(|(_, operations)| operations)
            .unwrap_or_default();
        let implementation = operations.keys().fold(Methods::new(), |offered, name| {
            offered.with(name.clone(), |_| Ok(None))
        });
        match self.context.provide(id, Arc::new(implementation)) {
            Ok(()) => self.info(&format!("provided {id}")),
            Err(Answer::ContractMismatch { operation, .. }) => self.info(&format!(
                "refused {} {operation}",
                Answer::CONTRACT_MISMATCH
            )),
            Err(other) => self.info(&format!("refused {other}")),
        }
    }
}
