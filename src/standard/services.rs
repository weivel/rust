//! Typed access to the standard's services, each a wrapper over the definition its description bound: config,
//! secrets, paths and log of `services.h`, the events of `events.h`, the scopes of `scope.h` and the host provider of
//! `host.h`. A call the provider declines answers the binding's [`DescribedCallError`], its `detail` and `fix` the
//! provider's own.

use crate::context::Object;
use crate::host::{
    Answers, BoundDefinition, DescribedAnswer, DescribedCallError, DescribedHandle,
    HandedDefinition, HandedOperations, Inputs, Members, Tree, UnboundDefinition, Value,
};

const SETTING_TEXT: u32 = 1;
const SETTING_NUMBER: u32 = 2;
const SETTING_BOOLEAN: u32 = 3;

/// A log entry's level, `weivel_standard_log_level`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    /// `WEIVEL_STANDARD_LOG_TRACE`.
    Trace = 1,
    /// `WEIVEL_STANDARD_LOG_DEBUG`.
    Debug = 2,
    /// `WEIVEL_STANDARD_LOG_INFO`.
    Info = 3,
    /// `WEIVEL_STANDARD_LOG_WARN`.
    Warn = 4,
    /// `WEIVEL_STANDARD_LOG_ERROR`.
    Error = 5,
}

/// A setting's value, one of the kinds `services.h` publishes; kind NONE is never a value, so a key with none reads
/// as `None`.
#[derive(Debug, Clone, PartialEq)]
pub enum Setting {
    /// `WEIVEL_STANDARD_SETTING_TEXT`.
    Text(String),
    /// `WEIVEL_STANDARD_SETTING_NUMBER`, finite.
    Number(f64),
    /// `WEIVEL_STANDARD_SETTING_BOOLEAN`.
    Boolean(bool),
}

fn inputs<const N: usize>(pairs: [(&str, Value); N]) -> Inputs {
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

fn text(text: &str) -> Value {
    Value::Text(Some(text.to_owned()))
}

/// The answers of a call, none for one that answered NONE.
fn answered(answer: DescribedAnswer) -> Option<Answers> {
    match answer {
        DescribedAnswer::Answered(answers) => Some(answers),
        DescribedAnswer::None => None,
    }
}

fn member<'a>(members: &'a Members, name: &str) -> Option<&'a Value> {
    members.get(name)
}

fn text_member(members: &Members, name: &str) -> Option<String> {
    match member(members, name) {
        Some(Value::Text(text)) => text.clone(),
        _ => None,
    }
}

fn number_member(members: &Members, name: &str) -> Option<u64> {
    match member(members, name) {
        Some(Value::U32(number)) => Some(u64::from(*number)),
        Some(Value::U64(number)) => Some(*number),
        Some(Value::Size(number)) => Some(*number as u64),
        Some(Value::I64(number)) => u64::try_from(*number).ok(),
        _ => None,
    }
}

fn struct_answer(answers: &Answers, name: &str) -> Option<Members> {
    match answers.values().get(name) {
        Some(Value::Struct(members)) => Some(members.clone()),
        _ => None,
    }
}

fn fault(operation: &str, detail: &str) -> DescribedCallError {
    DescribedCallError {
        operation: operation.to_owned(),
        status: crate::host::CallStatus::ProviderFault,
        detail: Some(detail.to_owned()),
        fix: None,
    }
}

/// The definition `object` is, when a description bound it.
fn bound_of(object: &Object) -> Option<BoundDefinition> {
    object.downcast_ref::<BoundDefinition>().cloned()
}

fn setting_of(value: &Members) -> Option<Setting> {
    match number_member(value, "kind")? as u32 {
        SETTING_TEXT => Some(Setting::Text(
            text_member(value, "text").unwrap_or_default(),
        )),
        SETTING_NUMBER => match member(value, "number") {
            Some(Value::F64(number)) => Some(Setting::Number(*number)),
            _ => Some(Setting::Number(0.0)),
        },
        SETTING_BOOLEAN => Some(Setting::Boolean(number_member(value, "boolean") == Some(1))),
        _ => None,
    }
}

fn setting_value(setting: &Setting) -> Value {
    let members: Members = match setting {
        Setting::Text(text) => [
            ("kind".to_owned(), Value::U32(SETTING_TEXT)),
            ("text".to_owned(), Value::Text(Some(text.clone()))),
            ("text_length".to_owned(), Value::Size(text.len())),
        ]
        .into_iter()
        .collect(),
        Setting::Number(number) => [
            ("kind".to_owned(), Value::U32(SETTING_NUMBER)),
            ("number".to_owned(), Value::F64(*number)),
        ]
        .into_iter()
        .collect(),
        Setting::Boolean(boolean) => [
            ("kind".to_owned(), Value::U32(SETTING_BOOLEAN)),
            ("boolean".to_owned(), Value::U32(u32::from(*boolean))),
        ]
        .into_iter()
        .collect(),
    };
    Value::Struct(members)
}

/// The settings a host reads, `weivel_standard_config`.
#[derive(Debug, Clone)]
pub struct Config {
    bound: BoundDefinition,
}

impl Config {
    /// The config `object` is, when it is a definition a description bound.
    pub fn of(object: &Object) -> Option<Config> {
        bound_of(object).map(|bound| Config { bound })
    }

    /// One setting, `None` when the key is neither stored nor defaulted.
    pub fn get(&self, key: &str) -> Result<Option<Setting>, DescribedCallError> {
        let answer = self.bound.call("get", &inputs([("key", text(key))]))?;
        Ok(answered(answer)
            .and_then(|answers| struct_answer(&answers, "answer"))
            .and_then(|answer| match member(&answer, "value") {
                Some(Value::Struct(value)) => setting_of(value),
                _ => None,
            }))
    }

    /// Stores one setting, replacing any value it had.
    pub fn set(&self, key: &str, setting: &Setting) -> Result<(), DescribedCallError> {
        self.bound
            .call(
                "set",
                &inputs([("key", text(key)), ("value", setting_value(setting))]),
            )
            .map(|_| ())
    }

    /// Every setting, the provider's defaults merged with what the host stores, each key once, in the provider's
    /// order.
    pub fn all(&self) -> Result<Vec<(String, Setting)>, DescribedCallError> {
        let answer = self.bound.call("all", &Inputs::new())?;
        let settings = answered(answer)
            .and_then(|answers| struct_answer(&answers, "settings"))
            .unwrap_or_default();
        let listed = match member(&settings, "settings") {
            Some(Value::Array(listed)) => listed.clone(),
            _ => Vec::new(),
        };
        Ok(listed
            .iter()
            .filter_map(|setting| {
                let Value::Struct(setting) = setting else {
                    return None;
                };
                let key = text_member(setting, "key")?;
                match member(setting, "value") {
                    Some(Value::Struct(value)) => setting_of(value).map(|value| (key, value)),
                    _ => None,
                }
            })
            .collect())
    }

    /// The file `set` writes, the one a user edits by hand, as an absolute path; `None` when the provider keeps the
    /// settings in no file.
    pub fn settings_file(&self) -> Result<Option<String>, DescribedCallError> {
        let answer = self.bound.call("settings_file", &Inputs::new())?;
        Ok(answered(answer)
            .and_then(|answers| struct_answer(&answers, "file"))
            .and_then(|file| text_member(&file, "path")))
    }

    /// One setting whole, as a value tree, `None` when the key is neither stored nor defaulted.
    pub fn get_tree(&self, key: &str) -> Result<Option<Tree>, DescribedCallError> {
        let answer = self.bound.call("get_tree", &inputs([("key", text(key))]))?;
        Ok(
            answered(answer).and_then(|answers| match answers.values().get("tree") {
                Some(Value::Struct(tree)) => match member(tree, "root") {
                    Some(Value::Tree(root)) => Some(root.clone()),
                    _ => None,
                },
                Some(Value::Tree(root)) => Some(root.clone()),
                _ => None,
            }),
        )
    }
}

/// The secrets a host keeps, `weivel_standard_secrets`.
#[derive(Debug, Clone)]
pub struct Secrets {
    bound: BoundDefinition,
}

impl Secrets {
    /// The secrets `object` is, when it is a definition a description bound.
    pub fn of(object: &Object) -> Option<Secrets> {
        bound_of(object).map(|bound| Secrets { bound })
    }

    /// One secret, `None` when the name holds none.
    pub fn get(&self, name: &str) -> Result<Option<Vec<u8>>, DescribedCallError> {
        let answer = self.bound.call("get", &inputs([("name", text(name))]))?;
        Ok(answered(answer)
            .and_then(|answers| struct_answer(&answers, "secret"))
            .map(|secret| match member(&secret, "bytes") {
                Some(Value::Bytes(bytes)) => bytes.clone(),
                _ => Vec::new(),
            }))
    }

    /// Stores one secret, replacing any value it had.
    pub fn set(&self, name: &str, bytes: &[u8]) -> Result<(), DescribedCallError> {
        self.bound
            .call(
                "set",
                &inputs([
                    ("name", text(name)),
                    ("bytes", Value::Bytes(bytes.to_vec())),
                ]),
            )
            .map(|_| ())
    }

    /// Removes one secret; removing one that is not there succeeds.
    pub fn remove(&self, name: &str) -> Result<(), DescribedCallError> {
        self.bound
            .call("remove", &inputs([("name", text(name))]))
            .map(|_| ())
    }
}

/// The absolute directories a host stores files in, `weivel_standard_paths`.
#[derive(Debug, Clone)]
pub struct Paths {
    bound: BoundDefinition,
}

impl Paths {
    /// The paths `object` is, when it is a definition a description bound.
    pub fn of(object: &Object) -> Option<Paths> {
        bound_of(object).map(|bound| Paths { bound })
    }

    fn directory(&self, operation: &str) -> Result<String, DescribedCallError> {
        let answer = self.bound.call(operation, &Inputs::new())?;
        answered(answer)
            .and_then(|answers| match answers.value() {
                Some(Value::Text(Some(directory))) => Some(directory.clone()),
                _ => None,
            })
            .ok_or_else(|| fault(operation, "the provider answered no directory"))
    }

    /// Where files that can be rebuilt are kept.
    pub fn cache(&self) -> Result<String, DescribedCallError> {
        self.directory("cache")
    }

    /// Where settings files are kept.
    pub fn config(&self) -> Result<String, DescribedCallError> {
        self.directory("config")
    }

    /// The directory the host offers as the plugin's own.
    pub fn plugin(&self) -> Result<String, DescribedCallError> {
        self.directory("plugin")
    }
}

/// The log a host writes, `weivel_standard_log`.
#[derive(Debug, Clone)]
pub struct Log {
    bound: BoundDefinition,
}

impl Log {
    /// The log `object` is, when it is a definition a description bound.
    pub fn of(object: &Object) -> Option<Log> {
        bound_of(object).map(|bound| Log { bound })
    }

    /// Writes one entry at `level`, with `fields` as a record when there are any.
    pub fn write(
        &self,
        level: LogLevel,
        message: &str,
        fields: Option<&Tree>,
    ) -> Result<(), DescribedCallError> {
        let mut given = inputs([
            ("level", Value::U32(level as u32)),
            ("message", text(message)),
        ]);
        if let Some(fields) = fields {
            given.insert("fields".to_owned(), Value::Tree(fields.clone()));
        }
        self.bound.call("write", &given).map(|_| ())
    }
}

/// One event as a listener hears it, `weivel_standard_event`.
#[derive(Debug, Clone, PartialEq)]
pub struct HeardEvent {
    /// The topic it was published on.
    pub topic: String,
    /// The identity of the plugin that published it, filled by the host, never by the publisher.
    pub publisher: String,
    /// What was published, `None` for nothing, a value of kind NONE.
    pub payload: Option<Tree>,
    /// How many events of this subscription its full queue dropped since the event heard before this one.
    pub dropped: u64,
}

fn heard_event(inputs: &Members) -> Option<HeardEvent> {
    let Some(Value::Struct(event)) = inputs.get("event") else {
        return None;
    };
    Some(HeardEvent {
        topic: text_member(event, "topic").unwrap_or_default(),
        publisher: text_member(event, "publisher").unwrap_or_default(),
        payload: match member(event, "payload") {
            Some(Value::Tree(tree)) => Some(tree.clone()),
            _ => None,
        },
        dropped: number_member(event, "dropped").unwrap_or(0),
    })
}

/// A plugin's own events, `weivel_standard_events`: it publishes on the topics its manifest declares it publishes,
/// and subscribes to those it declares it subscribes to; anything else is refused.
#[derive(Debug, Clone)]
pub struct Events {
    bound: BoundDefinition,
}

/// One subscription: its listener is heard until it is released, by [`Subscription::release`] or its drop, and never
/// once that has returned. A release made inside its own listener takes effect when the listener returns.
#[derive(Debug)]
pub struct Subscription {
    handle: DescribedHandle,
    _listener: HandedDefinition,
}

impl Subscription {
    /// Ends the subscription.
    pub fn release(self) {}
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.handle.release();
    }
}

impl Events {
    /// The events `object` is, when it is a definition a description bound.
    pub fn of(object: &Object) -> Option<Events> {
        bound_of(object).map(|bound| Events { bound })
    }

    /// Publishes `payload`, `None` for nothing, to every subscription to `topic` open now; it never waits for a
    /// listener.
    pub fn publish(&self, topic: &str, payload: Option<&Tree>) -> Result<(), DescribedCallError> {
        let payload = payload.cloned().map_or(Value::NoValue, Value::Tree);
        self.bound
            .call(
                "publish",
                &inputs([("topic", text(topic)), ("payload", payload)]),
            )
            .map(|_| ())
    }

    /// Subscribes `listener` to `topic`: it hears every event published on it from now on, on the host program's
    /// thread, until the subscription is released.
    pub fn subscribe(
        &self,
        topic: &str,
        listener: impl Fn(&HeardEvent) + Send + Sync + 'static,
    ) -> Result<Subscription, DescribedCallError> {
        let hear = HandedOperations::new().with("hear", move |inputs: &Members| {
            if let Some(event) = heard_event(inputs) {
                listener(&event);
            }
            Ok(())
        });
        let handed = self.bound.hand_in("subscribe", "listener", hear)?;
        let answer = self.bound.call(
            "subscribe",
            &inputs([
                ("topic", text(topic)),
                ("listener", Value::Handed(handed.clone())),
            ]),
        )?;
        match answered(answer).and_then(|answers| answers.values().get("subscription").cloned()) {
            Some(Value::Handle(handle)) => Ok(Subscription {
                handle,
                _listener: handed,
            }),
            _ => Err(fault("subscribe", "the provider answered no subscription")),
        }
    }
}

/// One plugin's own services, as the scopes' `open` answered them, each valid until [`Scope::release`].
#[derive(Debug)]
pub struct Scope {
    answers: Answers,
    /// Its config, when the provider offers the plugin one.
    pub config: Option<BoundDefinition>,
    /// Its secrets, when the provider offers the plugin any.
    pub secrets: Option<BoundDefinition>,
    /// Its paths, when the provider offers the plugin any.
    pub paths: Option<BoundDefinition>,
    /// Its log, when the provider offers the plugin one.
    pub log: Option<BoundDefinition>,
    /// The further services it answers beside the four, in its order; none from a provider writing nothing past
    /// `storage`.
    pub services: Vec<ScopeService>,
}

/// A further service a scope answers its plugin, `weivel_standard_scope_service`: a definition made for that plugin
/// alone, under an id its provider names.
#[derive(Debug, Clone)]
pub struct ScopeService {
    /// Its id, none for NULL.
    pub id: Option<String>,
    /// Its definition, none for NULL, bound through the description beside it only once its reader binds it.
    pub definition: Option<UnboundDefinition>,
}

fn scope_services(members: &Members) -> Vec<ScopeService> {
    let Some(Value::Array(services)) = member(members, "services") else {
        return Vec::new();
    };
    services
        .iter()
        .map(|service| {
            let Value::Struct(service) = service else {
                return ScopeService {
                    id: None,
                    definition: None,
                };
            };
            ScopeService {
                id: text_member(service, "id"),
                definition: match member(service, "definition") {
                    Some(Value::Unbound(unbound)) => Some(unbound.clone()),
                    _ => None,
                },
            }
        })
        .collect()
}

impl Scope {
    /// Releases the scope: every definition it answered ends, and the provider frees it.
    pub fn release(&self) {
        self.answers.release();
    }
}

fn definition_member(members: &Members, name: &str) -> Option<BoundDefinition> {
    match member(members, name) {
        Some(Value::Definition(bound)) => Some(bound.clone()),
        _ => None,
    }
}

/// The scopes a host opens for its plugins, `weivel_standard_scopes`.
#[derive(Debug, Clone)]
pub struct Scopes {
    bound: BoundDefinition,
}

impl Scopes {
    /// The scopes `bound` serves.
    pub fn of(bound: BoundDefinition) -> Scopes {
        Scopes { bound }
    }

    /// Opens the scope of the plugin whose manifest is at `manifest_path`; `None` for a provider that answers NONE.
    pub fn open(&self, manifest_path: &str) -> Result<Option<Scope>, DescribedCallError> {
        let answer = self
            .bound
            .call("open", &inputs([("manifest_path", text(manifest_path))]))?;
        Ok(answered(answer).map(|answers| {
            let members = struct_answer(&answers, "scope").unwrap_or_default();
            Scope {
                config: definition_member(&members, "config"),
                secrets: definition_member(&members, "secrets"),
                paths: definition_member(&members, "paths"),
                log: definition_member(&members, "log"),
                services: scope_services(&members),
                answers,
            }
        }))
    }
}

/// What a run does, `weivel_standard_host_mode`.
pub mod host_modes {
    /// `WEIVEL_STANDARD_HOST_SERVE`.
    pub const SERVE: u32 = 1;
    /// `WEIVEL_STANDARD_HOST_ACTION`.
    pub const ACTION: u32 = 2;
}

/// What became of one plugin, `weivel_standard_host_plugin_state`.
pub mod plugin_states {
    /// `WEIVEL_STANDARD_HOST_ACTIVATED`.
    pub const ACTIVATED: u32 = 1;
    /// `WEIVEL_STANDARD_HOST_REFUSED`.
    pub const REFUSED: u32 = 2;
    /// `WEIVEL_STANDARD_HOST_FAILED`.
    pub const FAILED: u32 = 3;
}

/// One library the plan loads, `weivel_standard_host_library`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedLibrary {
    /// The path of its binary.
    pub binary: String,
    /// The path of its declaration.
    pub declaration: String,
}

/// One plugin the plan activates, `weivel_standard_host_plugin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPlugin {
    /// Its directory.
    pub directory: String,
    /// The path of its manifest.
    pub manifest: String,
    /// The path of its entry.
    pub entry: String,
}

/// Capabilities the run serves to other programs, `weivel_standard_host_export`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedExport {
    /// The capability ids.
    pub capabilities: Vec<String>,
    /// Where the program listens: a socket path, or a local pipe name on Windows.
    pub endpoint: Option<String>,
    /// The secret a connecting program proves it holds.
    pub secret: Vec<u8>,
}

/// Another program's export the run imports from, `weivel_standard_host_import`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedImport {
    /// Where the exporting program listens.
    pub endpoint: Option<String>,
    /// The secret that program checks.
    pub secret: Vec<u8>,
}

/// A run as `start` answered it, `weivel_standard_host_plan`: a NULL text, and a member past the size the provider
/// answered, is `None`, and so is a value of kind NONE.
#[derive(Debug, Clone, PartialEq)]
pub struct HostPlan {
    /// A [`host_modes`] mode, or another number, which is malformed.
    pub mode: u32,
    /// The libraries, in order.
    pub libraries: Vec<PlannedLibrary>,
    /// The plugins, in order.
    pub plugins: Vec<PlannedPlugin>,
    /// The manifest path of the plugin whose action an ACTION run runs.
    pub action_plugin: Option<String>,
    /// The action of the entry an ACTION run runs.
    pub action_name: Option<String>,
    /// What the action is handed.
    pub action_arguments: Option<Tree>,
    /// The service whose method an ACTION run calls.
    pub action_service: Option<String>,
    /// The method of `action_service` an ACTION run calls.
    pub action_method: Option<String>,
    /// How many events each subscription to `weivel.events` holds, 0 meaning the standard's default, as a plan from a
    /// provider compiled before it reads.
    pub event_queue_capacity: u32,
    /// What the run serves to other programs, each export at an endpoint of its own.
    pub exports: Vec<PlannedExport>,
    /// The other programs' exports the run imports from.
    pub imports: Vec<PlannedImport>,
}

/// What became of one plugin, as `started` is told it, `weivel_standard_host_outcome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostOutcome {
    /// The plugin's manifest path, as the plan named it.
    pub manifest: String,
    /// A [`plugin_states`] state.
    pub state: u32,
    /// Why it was refused or failed, not empty when set.
    pub detail: Option<String>,
}

/// One more import a tick asks of the running program, `weivel_standard_host_join`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostJoin {
    /// The provider's name for this one attempt, never 0.
    pub id: u64,
    /// Where the exporting program listens.
    pub endpoint: Option<String>,
    /// The secret that program checks.
    pub secret: Vec<u8>,
}

/// What a tick answered, `weivel_standard_host_next`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostNext {
    /// When to tick next.
    pub tick: NextTick,
    /// What the program is to connect to as well, each handed out once.
    pub joins: Vec<HostJoin>,
}

/// The state one join reached, as `joined` is told it, `weivel_standard_host_joined`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostJoined {
    /// The join's own `id`.
    pub id: u64,
    /// A `weivel_standard_host_join_state`.
    pub state: u32,
    /// A `weivel_standard_host_join_why` for a join not opened or ended, else 0.
    pub why: u32,
    /// Whether a join that ended had been listed.
    pub was_listed: bool,
    /// What happened, for a log and never for a decision.
    pub detail: Option<String>,
    /// Each capability an active mirror of a listed join provides, named once.
    pub capabilities: Vec<String>,
}

/// When to tick next, as `tick` answered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextTick {
    /// At these milliseconds since the Unix epoch.
    At(i64),
    /// Not by itself, only once a state of a join was told.
    Never,
    /// A `has_next` of neither 0 nor 1, which ends the run.
    Malformed(u32),
}

/// How an ACTION run's action ended, as `finished` is told it.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionEnding {
    /// It answered this value tree, `None` for nothing, a value of kind NONE.
    Answered(Option<Tree>),
    /// It failed, saying why.
    Failed(String),
}

fn planned_library(value: &Value) -> Option<PlannedLibrary> {
    let Value::Struct(members) = value else {
        return None;
    };
    Some(PlannedLibrary {
        binary: text_member(members, "binary").unwrap_or_default(),
        declaration: text_member(members, "declaration").unwrap_or_default(),
    })
}

fn planned_plugin(value: &Value) -> Option<PlannedPlugin> {
    let Value::Struct(members) = value else {
        return None;
    };
    Some(PlannedPlugin {
        directory: text_member(members, "directory").unwrap_or_default(),
        manifest: text_member(members, "manifest").unwrap_or_default(),
        entry: text_member(members, "entry").unwrap_or_default(),
    })
}

fn bytes_member(members: &Members, name: &str) -> Vec<u8> {
    match member(members, name) {
        Some(Value::Bytes(bytes)) => bytes.clone(),
        _ => Vec::new(),
    }
}

fn planned_export(value: &Value) -> Option<PlannedExport> {
    let Value::Struct(members) = value else {
        return None;
    };
    let capabilities = match member(members, "capabilities") {
        Some(Value::Texts(texts)) => texts.iter().flatten().cloned().collect(),
        _ => Vec::new(),
    };
    Some(PlannedExport {
        capabilities,
        endpoint: text_member(members, "endpoint"),
        secret: bytes_member(members, "secret"),
    })
}

fn planned_import(value: &Value) -> Option<PlannedImport> {
    let Value::Struct(members) = value else {
        return None;
    };
    Some(PlannedImport {
        endpoint: text_member(members, "endpoint"),
        secret: bytes_member(members, "secret"),
    })
}

fn array_member<T>(members: &Members, name: &str, each: fn(&Value) -> Option<T>) -> Vec<T> {
    match member(members, name) {
        Some(Value::Array(items)) => items.iter().filter_map(each).collect(),
        _ => Vec::new(),
    }
}

fn plan_of(members: &Members) -> HostPlan {
    HostPlan {
        mode: number_member(members, "mode").unwrap_or(0) as u32,
        libraries: array_member(members, "libraries", planned_library),
        plugins: array_member(members, "plugins", planned_plugin),
        action_plugin: text_member(members, "action_plugin"),
        action_name: text_member(members, "action_name"),
        action_arguments: match member(members, "action_arguments") {
            Some(Value::Tree(tree)) => Some(tree.clone()),
            _ => None,
        },
        action_service: text_member(members, "action_service"),
        action_method: text_member(members, "action_method"),
        event_queue_capacity: number_member(members, "event_queue_capacity")
            .and_then(|capacity| u32::try_from(capacity).ok())
            .unwrap_or(0),
        exports: array_member(members, "exports", planned_export),
        imports: array_member(members, "imports", planned_import),
    }
}

fn host_join(value: &Value) -> Option<HostJoin> {
    let Value::Struct(members) = value else {
        return None;
    };
    Some(HostJoin {
        id: number_member(members, "id").unwrap_or(0),
        endpoint: text_member(members, "endpoint"),
        secret: bytes_member(members, "secret"),
    })
}

fn next_of(members: &Members) -> HostNext {
    let at = match member(members, "next") {
        Some(Value::I64(at)) => *at,
        _ => 0,
    };
    HostNext {
        tick: match number_member(members, "has_next").unwrap_or(0) {
            0 => NextTick::Never,
            1 => NextTick::At(at),
            other => NextTick::Malformed(other as u32),
        },
        joins: array_member(members, "joins", host_join),
    }
}

fn joined_value(joined: &HostJoined) -> Value {
    let capabilities = joined.capabilities.iter().cloned().map(Some).collect();
    Value::Struct(
        [
            ("id".to_owned(), Value::U64(joined.id)),
            ("state".to_owned(), Value::U32(joined.state)),
            ("why".to_owned(), Value::U32(joined.why)),
            (
                "was_listed".to_owned(),
                Value::U32(u32::from(joined.was_listed)),
            ),
            ("detail".to_owned(), Value::Text(joined.detail.clone())),
            ("capabilities".to_owned(), Value::Texts(capabilities)),
        ]
        .into_iter()
        .collect(),
    )
}

fn outcome_value(outcome: &HostOutcome) -> Value {
    Value::Struct(
        [
            ("manifest".to_owned(), text(&outcome.manifest)),
            ("state".to_owned(), Value::U32(outcome.state)),
            ("detail".to_owned(), Value::Text(outcome.detail.clone())),
        ]
        .into_iter()
        .collect(),
    )
}

/// The provider a host program runs, `weivel_standard_host`.
#[derive(Debug, Clone)]
pub struct HostProvider {
    bound: BoundDefinition,
}

impl HostProvider {
    /// The provider `bound` serves.
    pub fn of(bound: BoundDefinition) -> HostProvider {
        HostProvider { bound }
    }

    /// Asks the provider what to run, handing it the program's own arguments.
    pub fn start(&self, arguments: &[String]) -> Result<HostPlan, DescribedCallError> {
        let given = inputs([(
            "arguments",
            Value::Texts(arguments.iter().cloned().map(Some).collect()),
        )]);
        let answer = self.bound.call("start", &given)?;
        answered(answer)
            .and_then(|answers| struct_answer(&answers, "plan"))
            .map(|plan| plan_of(&plan))
            .ok_or_else(|| fault("start", "the provider answered no plan"))
    }

    /// Tells the provider what became of each plugin of the plan, in its order.
    pub fn started(&self, outcomes: &[HostOutcome]) -> Result<(), DescribedCallError> {
        let given = inputs([(
            "outcomes",
            Value::Array(outcomes.iter().map(outcome_value).collect()),
        )]);
        self.bound.call("started", &given).map(|_| ())
    }

    /// Lets the provider act on the time, milliseconds since the Unix epoch, and asks when to tick next and
    /// what to connect to.
    pub fn tick(&self, now: i64) -> Result<HostNext, DescribedCallError> {
        let answer = self
            .bound
            .call("tick", &inputs([("now", Value::I64(now))]))?;
        answered(answer)
            .and_then(|answers| struct_answer(&answers, "next"))
            .map(|next| next_of(&next))
            .ok_or_else(|| fault("tick", "the provider answered no next tick"))
    }

    /// Tells the provider which state a join reached. A provider that serves no `joined` answers the caller's mistake.
    pub fn joined(&self, joined: &HostJoined) -> Result<(), DescribedCallError> {
        self.bound
            .call("joined", &inputs([("change", joined_value(joined))]))
            .map(|_| ())
    }

    /// Tells the provider how the action ended.
    pub fn finished(&self, ending: &ActionEnding) -> Result<(), DescribedCallError> {
        let given = match ending {
            ActionEnding::Answered(result) => {
                inputs([("result", result.clone().map_or(Value::NoValue, Value::Tree))])
            }
            ActionEnding::Failed(failure) => inputs([("failure", text(failure))]),
        };
        self.bound.call("finished", &given).map(|_| ())
    }

    /// Ends the run, answering the code the program exits with.
    pub fn stop(&self) -> Result<u32, DescribedCallError> {
        let answer = self.bound.call("stop", &Inputs::new())?;
        answered(answer)
            .and_then(|answers| match answers.value() {
                Some(Value::U32(code)) => Some(*code),
                _ => None,
            })
            .ok_or_else(|| fault("stop", "the provider answered no exit code"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members<const N: usize>(pairs: [(&str, Value); N]) -> Members {
        pairs
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect()
    }

    #[test]
    fn a_tick_is_read_with_each_join_it_answers() {
        let join = members([
            ("id", Value::U64(7)),
            ("endpoint", text("there")),
            ("secret", Value::Bytes(vec![1; 32])),
        ]);
        let next = next_of(&members([
            ("has_next", Value::U32(1)),
            ("next", Value::I64(40)),
            ("joins", Value::Array(vec![Value::Struct(join)])),
        ]));
        assert_eq!(
            next,
            HostNext {
                tick: NextTick::At(40),
                joins: vec![HostJoin {
                    id: 7,
                    endpoint: Some("there".to_owned()),
                    secret: vec![1; 32],
                }],
            }
        );
    }
}
