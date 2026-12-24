//! The `host` vectors, as the kit's `docs/vectors/layer/host.md` says: each run's plugins and `stub-host.json` laid out
//! in a fresh directory, the crate's own host program run over it in process with the kit's `stub-host` as its
//! provider, the stop request sent once the record holds `stopAfter`, and the record and the exit code answered.
//!
//! Every plugin's entry is the suite's test plugins library, one `cdylib` loaded across the plugin seam, whose entry
//! reads what its plugin does from the vector's own words for it, written beside the run: the suite writes the
//! standard's path and the run's directory to [`run_pointer_file`], which the plugin finds by the process it runs in,
//! so one run of the host vectors at a time is laid out in a process, as `stub-host` itself keeps one run at a time.

use std::env::consts::DLL_SUFFIX;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use super::shapes::{self, DriverFailure, Members};
use crate::context::{HostLog, LogRecord, RUST_CONTRACT};
use crate::host::Tree;
use crate::program::{RunHostOptions, RunningHost, StopRequest, start_host};
use crate::standard::Json;

/// The one bound the kit sets on every wait of a `host` vector.
pub const HOST_VECTOR_BOUND: Duration = Duration::from_secs(30);

/// The symbol the suite's test plugins library exports its host vector entry under.
pub const HOST_VECTOR_ENTRY_SYMBOL: &str = "host_vector_entry";

/// The directory of the run in which each plugin's words are written, as `<name>.json`.
pub const PLUGIN_WORDS_DIRECTORY: &str = "plugins";

const RECORD_FILE: &str = "record.txt";
const STOP_SENT_FILE: &str = "stop-sent";
const POLL: Duration = Duration::from_millis(5);
const STEP_KINDS: &[&str] = &[
    "log",
    "logSetting",
    "set",
    "absent",
    "waitFor",
    "pause",
    "throw",
    "provide",
    "callScoped",
    "subscribe",
    "publish",
    "release",
    "greet",
    "greetAs",
    "count",
    "wait",
    "waitForTheEnd",
    "waitAndCancel",
    "awaitWithdrawn",
    "mirror",
];
const RELAY_ID: &str = "stub-host.relay";
const ACTION_KINDS: &[&str] = &["echo", "answer", "throw"];
const LONGEST_PAUSE: i64 = 10_000;
const CONSUMED_BY_DEFAULT: &[&str] = &[
    "weivel.config",
    "weivel.secrets",
    "weivel.paths",
    "weivel.log",
];
const EVENTS_ID: &str = "weivel.events";

/// What a `host` vector's run is made of besides the vector: the `stub-host` library, with its declarations beside it,
/// the core and the standard the program loads, and the suite's test plugins library.
#[derive(Debug, Clone)]
pub struct HostProgramFixtures {
    /// A build of the kit's `stub-host`, its `library.json` and the kit's other stub-host declarations beside it.
    pub stub_host: PathBuf,
    /// The core's shared library.
    pub core: PathBuf,
    /// The standard's shared library.
    pub standard: PathBuf,
    /// The test plugins library, exporting [`HOST_VECTOR_ENTRY_SYMBOL`].
    pub plugins: PathBuf,
}

/// The file this process's test plugins read the run from: the standard's path, then the directory of each run laid out,
/// a line each, where a plugin finds its words under its own name.
pub fn run_pointer_file() -> PathBuf {
    std::env::temp_dir().join(format!(
        "weivel-rust-host-vector-run-{}",
        std::process::id()
    ))
}

/// Taken for each run the pointer file names, so no two runs of this process lay one out at once.
static ONE_POINTED_RUN_AT_A_TIME: Mutex<()> = Mutex::new(());

/// The pointer file written for one run, which no other run of this process may take until it is dropped, when the
/// file is removed.
pub struct RunPointer {
    _turn: MutexGuard<'static, ()>,
}

impl Drop for RunPointer {
    fn drop(&mut self) {
        let _ = fs::remove_file(run_pointer_file());
    }
}

/// Points this process's test plugins at the run in `directory` over the standard at `standard`, waiting for any run
/// pointed at before to end.
pub fn point_runs_at(standard: &Path, directory: &Path) -> Result<RunPointer, DriverFailure> {
    point_runs_at_every(standard, &[directory])
}

/// Points this process's test plugins at the runs in `directories`, as [`point_runs_at`] points them at one.
pub fn point_runs_at_every(
    standard: &Path,
    directories: &[&Path],
) -> Result<RunPointer, DriverFailure> {
    let turn = ONE_POINTED_RUN_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut pointer = format!("{}\n", standard.display());
    for directory in directories {
        pointer.push_str(&format!("{}\n", directory.display()));
    }
    write_file(&run_pointer_file(), &pointer)?;
    Ok(RunPointer { _turn: turn })
}

/// A log that keeps nothing: a vector judges the record, and what the program logs on the way is not part of it.
struct QuietLog;

impl HostLog for QuietLog {
    fn write(&self, _: &LogRecord) {}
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

fn tree_text(tree: &Tree, key: &str) -> Option<String> {
    match tree_member(tree, key) {
        Some(Tree::Text(text)) => Some(text.clone()),
        _ => None,
    }
}

fn json_of(tree: &Tree) -> Result<String, DriverFailure> {
    tree.to_json().map_err(|refused| refused.to_string())
}

fn write_file(path: &Path, text: &str) -> Result<(), DriverFailure> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)
            .map_err(|error| format!("{} could not be made: {error}", directory.display()))?;
    }
    fs::write(path, text)
        .map_err(|error| format!("{} could not be written: {error}", path.display()))
}

fn is_non_empty_text(json: &Json) -> bool {
    json.as_text().is_some_and(|text| !text.is_empty())
}

/// A `subscribe` step: its topic, whether it is quiet, and the steps its listener runs, each of its own kind.
fn is_subscribe_of_its_kind(step: &Members) -> bool {
    step.keys()
        .all(|key| ["subscribe", "quiet", "onHear"].contains(&key.as_str()))
        && is_non_empty_text(&step["subscribe"])
        && step
            .get("quiet")
            .is_none_or(|quiet| quiet.as_bool().is_some())
        && step.get("onHear").is_none_or(|steps| {
            steps.as_array().is_some_and(|steps| {
                steps
                    .iter()
                    .all(|step| step.as_object().is_some_and(is_step_of_its_kind))
            })
        })
}

/// A `publish` step: its topic, any payload, and how many times, a whole number from 1.
fn is_publish_of_its_kind(publish: &Json) -> bool {
    let Some(publish) = publish.as_object() else {
        return false;
    };
    publish
        .keys()
        .all(|key| ["topic", "payload", "times"].contains(&key.as_str()))
        && publish.get("topic").is_some_and(is_non_empty_text)
        && publish.get("times").is_none_or(|times| {
            times
                .as_number()
                .is_some_and(|times| times.fract() == 0.0 && times >= 1.0)
        })
}

fn is_step_of_its_kind(step: &Members) -> bool {
    let Some(kind) = STEP_KINDS.iter().find(|kind| step.contains_key(**kind)) else {
        return false;
    };
    if *kind == "subscribe" {
        return is_subscribe_of_its_kind(step);
    }
    let expected: &[&str] = if *kind == "set" {
        &["set", "to"]
    } else {
        &[kind]
    };
    if step.len() != expected.len() || !expected.iter().all(|key| step.contains_key(*key)) {
        return false;
    }
    match *kind {
        "waitFor" | "provide" | "callScoped" | "release" => is_non_empty_text(&step[*kind]),
        "publish" => is_publish_of_its_kind(&step[*kind]),
        "pause" => step[*kind].as_number().is_some_and(|millis| {
            millis.fract() == 0.0 && (1.0..=LONGEST_PAUSE as f64).contains(&millis)
        }),
        _ => true,
    }
}

fn is_action_of_its_kind(action: &Members) -> bool {
    let steps_hold_kinds = match action.get("steps") {
        None => true,
        Some(steps) => steps.as_array().is_some_and(|steps| {
            steps
                .iter()
                .all(|step| step.as_object().is_some_and(is_step_of_its_kind))
        }),
    };
    let kinds: Vec<&String> = action.keys().filter(|key| *key != "steps").collect();
    steps_hold_kinds
        && (kinds.is_empty() || (kinds.len() == 1 && ACTION_KINDS.contains(&kinds[0].as_str())))
}

/// Refuses a step or an action of a kind the suite's plugins do not realise, so a vector cannot pass unread.
fn refuse_unknown(name: &str, plugin: &Members) -> Result<(), DriverFailure> {
    let place = format!("the plugin {name}");
    if let Some(steps) = plugin.get("activate") {
        for step in shapes::objects(&place, plugin, "activate")? {
            if !is_step_of_its_kind(step) {
                return Err(format!(
                    "{place}'s step {steps:?} is of no kind the suite realises"
                ));
            }
        }
    }
    let mut named: Vec<(&str, &Members)> = Vec::new();
    if let Some(actions) = plugin.get("actions") {
        named.extend(
            shapes::object(&place, actions)?
                .iter()
                .filter_map(|(name, action)| {
                    action.as_object().map(|action| (name.as_str(), action))
                }),
        );
    }
    for key in ["provides", "implements"] {
        if let Some(ids) = plugin.get(key) {
            for methods in shapes::object(&place, ids)?.values() {
                named.extend(shapes::object(&place, methods)?.iter().filter_map(
                    |(name, method)| method.as_object().map(|method| (name.as_str(), method)),
                ));
            }
        }
    }
    match named
        .into_iter()
        .find(|(_, action)| !is_action_of_its_kind(action))
    {
        Some((action, _)) => Err(format!(
            "{place}'s {action} is of no kind the suite realises"
        )),
        None => Ok(()),
    }
}

/// Keys of a plugin's `provides` or `implements` in the order the vector writes them.
fn keys_in_order(plugin: &Tree, key: &str) -> Vec<Tree> {
    match tree_member(plugin, key) {
        Some(Tree::Record(ids)) => ids.iter().map(|(id, _)| Tree::Text(id.clone())).collect(),
        _ => Vec::new(),
    }
}

/// The capabilities of the standard's `described` test library a plugin whose `mirrors` is `provides` provides, and
/// one whose `mirrors` is `consumes` consumes.
const MIRROR_IDS: [&str; 2] = ["described.mirroring", "described.walking"];
const SUBSCRIPTIONS_ID: &str = "wire.subscriptions";

/// The manifest of the vector's plugin `name`: consuming the four standard ids, and `weivel.events` beside them when
/// it carries `events`, unless it carries `consumes`, providing the services of its `provides` and the capabilities of
/// its `implements`, and declaring its `events` as written.
fn manifest_of(name: &str, plugin: &Members, in_order: &Tree, entry: &str) -> Tree {
    let events = tree_member(in_order, "events");
    let consumes = match tree_member(in_order, "consumes") {
        Some(Tree::List(ids)) => ids.clone(),
        Some(_) => Vec::new(),
        None => CONSUMED_BY_DEFAULT
            .iter()
            .chain(events.map(|_| &EVENTS_ID))
            .map(|id| Tree::Text((*id).to_owned()))
            .collect(),
    };
    let mut services = vec![("consumes".to_owned(), Tree::List(consumes))];
    let provided = keys_in_order(in_order, "provides");
    if !provided.is_empty() {
        services.push(("provides".to_owned(), Tree::List(provided)));
    }
    let mut manifest = vec![
        ("importName".to_owned(), Tree::Text(name.to_owned())),
        ("language".to_owned(), Tree::Text("rust".to_owned())),
        ("entry".to_owned(), Tree::Text(entry.to_owned())),
        ("services".to_owned(), Tree::Record(services)),
    ];
    let mut provided = keys_in_order(in_order, "implements");
    let relay = plugin.get("relay").and_then(Json::as_text);
    let mut relays = vec![Tree::Text(RELAY_ID.to_owned())];
    if let Some(also) = plugin.get("relayAlsoAs").and_then(Json::as_text) {
        relays.push(Tree::Text(also.to_owned()));
    }
    if relay == Some("provides") {
        provided.extend(relays.iter().cloned());
    }
    let mirrors = plugin.get("mirrors").and_then(Json::as_text);
    let mirrored = || MIRROR_IDS.iter().map(|id| Tree::Text((*id).to_owned()));
    if mirrors == Some("provides") {
        provided.extend(mirrored());
    }
    let subscriptions = plugin.get("subscriptions").and_then(Json::as_text);
    let subscribed = || Tree::Text(SUBSCRIPTIONS_ID.to_owned());
    if subscriptions == Some("provides") {
        provided.push(subscribed());
    }
    let mut consumed = Vec::new();
    if relay == Some("consumes") {
        consumed.extend(relays);
    }
    if mirrors == Some("consumes") {
        consumed.extend(mirrored());
    }
    if subscriptions == Some("consumes") {
        consumed.push(subscribed());
    }
    let mut capabilities = Vec::new();
    if !provided.is_empty() {
        capabilities.push(("provides".to_owned(), Tree::List(provided)));
    }
    if !consumed.is_empty() {
        capabilities.push(("consumes".to_owned(), Tree::List(consumed)));
    }
    if !capabilities.is_empty() {
        manifest.push(("capabilities".to_owned(), Tree::Record(capabilities)));
    }
    if let Some(events) = events {
        manifest.push(("events".to_owned(), events.clone()));
    }
    let contracts = contracts_of(&manifest, in_order);
    manifest.push(("contracts".to_owned(), contracts));
    Tree::Record(manifest)
}

/// The contracts of `manifest`: Rust's own and every id it lists at revision 1, but for what the vector's `plugin` says
/// otherwise or adds, `{language}` standing for Rust's own.
fn contracts_of(manifest: &[(String, Tree)], plugin: &Tree) -> Tree {
    let mut contracts = vec![(RUST_CONTRACT.to_owned(), Tree::Number(1.0))];
    let mut state =
        |id: &str, revision: Tree| match contracts.iter_mut().find(|(named, _)| named == id) {
            Some((_, stated)) => *stated = revision,
            None => contracts.push((id.to_owned(), revision)),
        };
    let listing = manifest
        .iter()
        .filter(|(part, _)| part == "services" || part == "capabilities");
    for side in listing
        .flat_map(|(_, declared)| ["provides", "consumes"].map(|side| tree_member(declared, side)))
    {
        let Some(Tree::List(entries)) = side else {
            continue;
        };
        for entry in entries {
            if let Tree::Text(id) = entry {
                state(id, Tree::Number(1.0));
            } else if let Some(Tree::Text(id)) = tree_member(entry, "id") {
                state(id, Tree::Number(1.0));
            }
        }
    }
    if let Some(Tree::Record(stated)) = tree_member(plugin, "contracts") {
        for (id, revision) in stated {
            let id = if id == "{language}" {
                RUST_CONTRACT
            } else {
                id
            };
            state(id, revision.clone());
        }
    }
    Tree::Record(contracts)
}

/// What one run is laid out from.
struct Given<'a> {
    plugins: Vec<&'a Members>,
    plugins_in_order: Vec<&'a Tree>,
    stub_host: &'a Tree,
}

impl Given<'_> {
    fn plugin(&self, name: &str) -> Result<(&Members, &Tree), DriverFailure> {
        let index = self
            .plugins
            .iter()
            .position(|plugin| plugin.get("name").and_then(Json::as_text) == Some(name))
            .ok_or_else(|| format!("the vector gives no steps for the plugin {name}"))?;
        let in_order = self
            .plugins_in_order
            .get(index)
            .ok_or_else(|| format!("the vector's plugin {name} reads in two shapes"))?;
        Ok((self.plugins[index], in_order))
    }
}

fn library_of(library: &Tree, stub_host: &Path) -> Tree {
    let Some(declaration) = tree_text(library, "stubHostDeclaration") else {
        return library.clone();
    };
    let beside = stub_host.parent().unwrap_or(Path::new(""));
    Tree::Record(vec![
        (
            "binary".to_owned(),
            Tree::Text(stub_host.to_string_lossy().into_owned()),
        ),
        (
            "declaration".to_owned(),
            Tree::Text(beside.join(declaration).to_string_lossy().into_owned()),
        ),
    ])
}

/// Lays the run out in `directory`: each plugin's manifest, unless its `unreadableManifest` is true, and its words,
/// then `stub-host.json` naming the test plugins library as every plugin's entry and each library, one naming a
/// stub-host declaration as `stub-host` under it.
fn lay_out(
    given: &Given<'_>,
    directory: &Path,
    fixtures: &HostProgramFixtures,
    run: &RunPlace,
) -> Result<(), DriverFailure> {
    let entry_file = format!("weivel_test_plugins{DLL_SUFFIX}");
    let entry_path = Tree::Text(fixtures.plugins.to_string_lossy().into_owned());
    let Some(Tree::Record(stub_host)) = Some(given.stub_host) else {
        return Err("the vector's stubHost is not an object".to_owned());
    };
    let mut written = Vec::new();
    for (key, value) in stub_host {
        let rewritten = match (key.as_str(), value) {
            ("plugins", Tree::List(plugins)) => {
                let mut entries = Vec::new();
                for stub in plugins {
                    let name = tree_text(stub, "name").ok_or("a stub-host plugin has no name")?;
                    let (plugin, in_order) = given.plugin(&name)?;
                    refuse_unknown(&name, plugin)?;
                    if plugin.get("unreadableManifest").and_then(Json::as_bool) != Some(true) {
                        let manifest = tree_text(stub, "manifest")
                            .ok_or("a stub-host plugin has no manifest")?;
                        write_file(
                            &directory.join(manifest),
                            &json_of(&manifest_of(&name, plugin, in_order, &entry_file))?,
                        )?;
                    }
                    write_file(
                        &directory
                            .join(PLUGIN_WORDS_DIRECTORY)
                            .join(format!("{name}.json")),
                        &json_of(in_order)?,
                    )?;
                    let Tree::Record(mut members) = stub.clone() else {
                        return Err(format!("the stub-host plugin {name} is not an object"));
                    };
                    members.push(("entry".to_owned(), entry_path.clone()));
                    entries.push(Tree::Record(members));
                }
                Tree::List(entries)
            }
            ("libraries", Tree::List(libraries)) => Tree::List(
                libraries
                    .iter()
                    .map(|library| library_of(library, &run.stub_host))
                    .collect(),
            ),
            ("exports" | "imports", Tree::List(crossings)) => Tree::List(
                crossings
                    .iter()
                    .map(|crossing| with_endpoint(crossing, &run.endpoints))
                    .collect(),
            ),
            _ => value.clone(),
        };
        written.push((key.clone(), rewritten));
    }
    write_file(
        &directory.join("stub-host.json"),
        &json_of(&Tree::Record(written))?,
    )
}

/// The complete lines of the record: a line counts once the newline after it is written.
fn record_lines(directory: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(directory.join(RECORD_FILE)) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect();
    lines.pop();
    lines
}

fn fresh_directory() -> Result<PathBuf, DriverFailure> {
    static RUNS: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "weivel-rust-host-vector-{}-{}",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory)
        .map_err(|error| format!("{} could not be made: {error}", directory.display()))?;
    Ok(directory)
}

/// Waits for the run's exit code within the bound, measured from `since`.
fn ended_within(
    exits: &mpsc::Receiver<u32>,
    since: Instant,
    what: &str,
) -> Result<u32, DriverFailure> {
    let left = HOST_VECTOR_BOUND.saturating_sub(since.elapsed());
    exits
        .recv_timeout(left)
        .map_err(|_| format!("the run did not end within {HOST_VECTOR_BOUND:?} of {what}"))
}

/// Sends the run its stop request once the record holds `stop_after`, then writes `stop-sent`, as the kit says, and
/// answers the exit code.
fn drive_to_the_end(
    directory: &Path,
    stop: &StopRequest,
    exits: &mpsc::Receiver<u32>,
    stop_after: Option<&str>,
) -> Result<u32, DriverFailure> {
    let started = Instant::now();
    let Some(line) = stop_after else {
        return ended_within(exits, started, "starting");
    };
    while !record_lines(directory)
        .iter()
        .any(|recorded| recorded == line)
    {
        if let Ok(exit) = exits.try_recv() {
            return Err(format!(
                "the run ended, exiting {exit}, before the record held {line:?}"
            ));
        }
        if started.elapsed() > HOST_VECTOR_BOUND {
            stop.request();
            let _ = ended_within(exits, Instant::now(), "its stop request");
            return Err(format!(
                "the record did not hold {line:?} within {HOST_VECTOR_BOUND:?} of the run starting"
            ));
        }
        std::thread::sleep(POLL);
    }
    if let Ok(exit) = exits.try_recv() {
        return Ok(exit);
    }
    stop.request();
    write_file(&directory.join(STOP_SENT_FILE), "")?;
    ended_within(exits, Instant::now(), "its stop request")
}

/// Where one run of a vector is laid out: the `stub-host` it loads, and the platform endpoint each endpoint name of
/// its `exports` and `imports` stands for.
struct RunPlace {
    stub_host: PathBuf,
    endpoints: Endpoints,
}

/// The platform endpoint of each endpoint name, the same in both runs of one vector.
#[derive(Clone)]
struct Endpoints {
    /// The directory a socket is made in, or `None` on Windows, where an endpoint is a local pipe name.
    sockets: Option<PathBuf>,
    unique: String,
}

impl Endpoints {
    fn new(directory: &Path) -> Endpoints {
        let unique = directory
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Endpoints {
            sockets: (!cfg!(windows))
                .then(|| PathBuf::from(format!("/tmp/wr-{}", short_name(&unique)))),
            unique,
        }
    }

    fn of(&self, name: &str) -> String {
        match &self.sockets {
            Some(directory) => directory.join(name).to_string_lossy().into_owned(),
            None => format!(r"\\.\pipe\{}-{name}", self.unique),
        }
    }

    fn make(&self) -> Result<(), DriverFailure> {
        let Some(directory) = &self.sockets else {
            return Ok(());
        };
        let _ = fs::remove_dir_all(directory);
        fs::create_dir_all(directory)
            .map_err(|error| format!("{} could not be made: {error}", directory.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).map_err(|error| {
                format!(
                    "{} could not be kept the user's: {error}",
                    directory.display()
                )
            })?;
        }
        Ok(())
    }

    fn remove(&self) {
        if let Some(directory) = &self.sockets {
            let _ = fs::remove_dir_all(directory);
        }
    }
}

/// A name short enough to keep a socket path under the platform's limit.
fn short_name(unique: &str) -> String {
    let digest = unique.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{digest:016x}")
}

fn with_endpoint(crossing: &Tree, endpoints: &Endpoints) -> Tree {
    let Tree::Record(members) = crossing else {
        return crossing.clone();
    };
    Tree::Record(
        members
            .iter()
            .map(|(key, value)| match (key.as_str(), value) {
                ("endpoint", Tree::Text(name)) => (key.clone(), Tree::Text(endpoints.of(name))),
                _ => (key.clone(), value.clone()),
            })
            .collect(),
    )
}

/// A run started on a thread of its own: its stop request and where its exit code arrives.
struct Started {
    stop: StopRequest,
    exits: mpsc::Receiver<u32>,
    /// The run once it started.
    running: std::sync::Arc<Mutex<Option<RunningHost>>>,
}

fn start_run(
    directory: &Path,
    arguments: Vec<String>,
    fixtures: &HostProgramFixtures,
    stub_host: &Path,
) -> Result<Started, DriverFailure> {
    let mut options = RunHostOptions::new(stub_host, &fixtures.core, &fixtures.standard);
    options.arguments = std::iter::once(directory.to_string_lossy().into_owned())
        .chain(arguments)
        .collect();
    options.log = Some(std::sync::Arc::new(QuietLog));
    options.entry_symbol = Some(HOST_VECTOR_ENTRY_SYMBOL.to_owned());
    let stop = options.stop.clone();
    let (exited, exits) = mpsc::channel();
    let running = std::sync::Arc::new(Mutex::new(None));
    let started = running.clone();
    std::thread::Builder::new()
        .name("weivel-host-vector".to_owned())
        .spawn(move || {
            let run = start_host(options);
            let ended = run.ended();
            *started
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(run);
            let _ = exited.send(ended.wait());
        })
        .map_err(|error| format!("the run's thread could not be started: {error}"))?;
    Ok(Started {
        stop,
        exits,
        running,
    })
}

/// One run of a vector as its words give it.
struct RunWords<'a> {
    given: Given<'a>,
    arguments: Vec<String>,
    stop_after: Option<String>,
}

fn run_words<'a>(
    given: &'a Members,
    given_in_order: &'a Tree,
    place: &str,
) -> Result<RunWords<'a>, DriverFailure> {
    let plugins_in_order = match tree_member(given_in_order, "plugins") {
        Some(Tree::List(plugins)) => plugins.iter().collect(),
        _ => Vec::new(),
    };
    let stub_host =
        tree_member(given_in_order, "stubHost").ok_or(format!("{place} has no stubHost"))?;
    let arguments = match given.get("arguments") {
        Some(_) => shapes::texts(place, given, "arguments")?,
        None => Vec::new(),
    };
    let stop_after = match given.get("stopAfter") {
        Some(_) => Some(shapes::text(place, given, "stopAfter")?),
        None => None,
    };
    Ok(RunWords {
        given: Given {
            plugins: shapes::objects(place, given, "plugins")?,
            plugins_in_order,
            stub_host,
        },
        arguments,
        stop_after,
    })
}

/// A copy of `stub-host` and every file beside it in a directory of its own, so a second run in this process loads
/// a library of its own, as the stub keeps one run open at a time.
fn copy_of_stub_host(stub_host: &Path, into: &Path) -> Result<PathBuf, DriverFailure> {
    let beside = stub_host.parent().ok_or("the stub-host has no directory")?;
    fs::create_dir_all(into)
        .map_err(|error| format!("{} could not be made: {error}", into.display()))?;
    let entries = fs::read_dir(beside)
        .map_err(|error| format!("{} could not be read: {error}", beside.display()))?;
    for entry in entries.flatten() {
        if entry.path().is_file() {
            fs::copy(entry.path(), into.join(entry.file_name())).map_err(|error| {
                format!("{} could not be copied: {error}", entry.path().display())
            })?;
        }
    }
    Ok(into.join(
        stub_host
            .file_name()
            .ok_or("the stub-host has no file name")?,
    ))
}

/// Waits within the bound until the record in `directory` holds `line`; fails once the run ended without it.
fn await_line(
    directory: &Path,
    line: &str,
    exits: &mpsc::Receiver<u32>,
) -> Result<(), DriverFailure> {
    let started = Instant::now();
    while !record_lines(directory)
        .iter()
        .any(|recorded| recorded == line)
    {
        if let Ok(exit) = exits.try_recv() {
            return Err(format!(
                "the exporter ended, exiting {exit}, before its record held {line:?}"
            ));
        }
        if started.elapsed() > HOST_VECTOR_BOUND {
            return Err(format!(
                "the exporter's record did not hold {line:?} within {HOST_VECTOR_BOUND:?}"
            ));
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

/// The exporting program of a vector with an `exporter`, started first and stopped once its `stopAfter` line is
/// recorded or the program witnessed ended.
struct Exporter {
    directory: PathBuf,
    started: Started,
    ended: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stopper: std::thread::JoinHandle<()>,
}

/// An exporter's `releaseAlone`: its plugin released alone once the witnessed run's record holds `after`.
#[derive(Clone)]
struct ReleaseAlone {
    plugin: String,
    after: String,
    witnessed: PathBuf,
}

impl Exporter {
    fn start(
        words: &RunWords<'_>,
        ready_after: &str,
        directory: PathBuf,
        fixtures: &HostProgramFixtures,
        endpoints: &Endpoints,
        release_alone: Option<ReleaseAlone>,
    ) -> Result<Exporter, DriverFailure> {
        let stub_host = copy_of_stub_host(&fixtures.stub_host, &directory.join("stub"))?;
        let run = RunPlace {
            stub_host: stub_host.clone(),
            endpoints: endpoints.clone(),
        };
        lay_out(&words.given, &directory, fixtures, &run)?;
        let started = start_run(&directory, words.arguments.clone(), fixtures, &stub_host)?;
        await_line(&directory, ready_after, &started.exits)?;
        let ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopper = {
            let (directory, stop, ended) = (directory.clone(), started.stop.clone(), ended.clone());
            let stop_after = words.stop_after.clone();
            let running = started.running.clone();
            let mut release_alone = release_alone;
            std::thread::spawn(move || {
                let deadline = Instant::now() + HOST_VECTOR_BOUND * 2;
                while !ended.load(Ordering::Acquire) && Instant::now() < deadline {
                    if let Some(release) = release_alone.take_if(|release| {
                        record_lines(&release.witnessed)
                            .iter()
                            .any(|seen| *seen == release.after)
                    }) && let Some(run) = &*running
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                    {
                        run.testing_release_plugin_alone(&release.plugin);
                    }
                    let recorded = stop_after.as_ref().is_some_and(|line| {
                        record_lines(&directory).iter().any(|seen| seen == line)
                    });
                    if recorded {
                        break;
                    }
                    std::thread::sleep(POLL);
                }
                stop.request();
            })
        };
        Ok(Exporter {
            directory,
            started,
            ended,
            stopper,
        })
    }

    /// Stops the exporter, once its stopper has, and answers its record and exit code.
    fn finish(self) -> (Vec<String>, Result<u32, DriverFailure>) {
        self.ended.store(true, Ordering::Release);
        let _ = self.stopper.join();
        let exit = ended_within(&self.started.exits, Instant::now(), "its stop request");
        (record_lines(&self.directory), exit)
    }
}

fn observed_of(
    then: &Members,
    record: &[String],
    exit: u32,
    exporter: Option<&(Vec<String>, u32)>,
) -> Result<Json, DriverFailure> {
    then.keys()
        .map(|key| {
            let observed = match key.as_str() {
                "record" => Json::Object(
                    [("equals".to_owned(), shapes::texts_json(record.to_vec()))].into(),
                ),
                "exit" => Json::Number(f64::from(exit)),
                "exitsNonZero" => Json::Bool(exit != 0),
                "exporter" => {
                    let (record, exit) =
                        exporter.ok_or("the vector's then holds exporter, and it has none")?;
                    let wanted = then
                        .get("exporter")
                        .ok_or("the vector's then has no exporter")?;
                    observed_of(
                        shapes::object("the vector's then exporter", wanted)?,
                        record,
                        *exit,
                        None,
                    )?
                }
                other => {
                    return Err(format!(
                        "the vector's then holds {other}, which a host run does not witness"
                    ));
                }
            };
            Ok((key.clone(), observed))
        })
        .collect::<Result<_, DriverFailure>>()
        .map(Json::Object)
}

/// The exporter's `releaseAlone`, `{plugin, after}`, watching the witnessed run's record in `witnessed`.
fn release_alone_of(
    exporter: &Members,
    witnessed: &Path,
) -> Result<Option<ReleaseAlone>, DriverFailure> {
    let Some(Json::Object(release)) = exporter.get("releaseAlone") else {
        return Ok(None);
    };
    let place = "the exporter's releaseAlone";
    Ok(Some(ReleaseAlone {
        plugin: shapes::text(place, release, "plugin")?,
        after: shapes::text(place, release, "after")?,
        witnessed: witnessed.to_owned(),
    }))
}

/// Runs one `host` vector and answers each field of its `then` from the run: `record` as `{equals: lines}`, `exit`
/// as the exit code, `exitsNonZero` as whether it was not 0, and `exporter` as the exporting program's own.
pub(super) fn witness(
    given: &Members,
    given_in_order: &Tree,
    then: &Members,
    fixtures: &HostProgramFixtures,
) -> Result<Json, DriverFailure> {
    let words = run_words(given, given_in_order, "the vector's given")?;
    let directory = fresh_directory()?;
    let endpoints = Endpoints::new(&directory);
    let exporter_words = match (
        given.get("exporter"),
        tree_member(given_in_order, "exporter"),
    ) {
        (Some(Json::Object(exporter)), Some(in_order)) => Some((
            run_words(exporter, in_order, "the vector's exporter")?,
            shapes::text("the vector's exporter", exporter, "readyAfter")?,
            release_alone_of(exporter, &directory)?,
        )),
        _ => None,
    };
    let exporter_directory = match exporter_words {
        Some(_) => Some(fresh_directory()?),
        None => None,
    };
    let mut pointed: Vec<&Path> = vec![&directory];
    pointed.extend(exporter_directory.as_deref());
    let ran = point_runs_at_every(&fixtures.standard, &pointed).and_then(|_pointer| {
        endpoints.make()?;
        let exporter = match (&exporter_words, &exporter_directory) {
            (Some((words, ready_after, release_alone)), Some(exporter_directory)) => {
                Some(Exporter::start(
                    words,
                    ready_after,
                    exporter_directory.clone(),
                    fixtures,
                    &endpoints,
                    release_alone.clone(),
                )?)
            }
            _ => None,
        };
        let run = RunPlace {
            stub_host: fixtures.stub_host.clone(),
            endpoints: endpoints.clone(),
        };
        let witnessed = lay_out(&words.given, &directory, fixtures, &run).and_then(|()| {
            let started = start_run(
                &directory,
                words.arguments.clone(),
                fixtures,
                &fixtures.stub_host,
            )?;
            drive_to_the_end(
                &directory,
                &started.stop,
                &started.exits,
                words.stop_after.as_deref(),
            )
        });
        let exported = exporter.map(Exporter::finish);
        Ok((witnessed, exported))
    });
    let record = record_lines(&directory);
    let _ = fs::remove_dir_all(&directory);
    if let Some(exporter_directory) = &exporter_directory {
        let _ = fs::remove_dir_all(exporter_directory);
    }
    endpoints.remove();
    let (witnessed, exported) = ran?;
    let exit = witnessed?;
    let exporter = match exported {
        Some((record, exit)) => Some((record, exit?)),
        None => None,
    };
    observed_of(then, &record, exit, exporter.as_ref())
}
