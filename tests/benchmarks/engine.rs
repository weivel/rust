//! The engine rows `rust.txt` may carry, each a call of the probe contract through the crate's host program over the
//! kit's C to C measure of the same call taken in the same run by the pinned kit's `weivel-benchmark-cross-process`:
//! `engine-stand-in`, `engine-run` and `engine-serve` over its `engine-round-trip-64`, `engine-callback` over its
//! `engine-callback`. Each reports the fastest of five repetitions, as the kit's rows do, and no row has a bound yet.

use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::env::consts::{DLL_PREFIX, DLL_SUFFIX, EXE_SUFFIX};
use std::fs;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use weivel_rust::conformance::{HOST_VECTOR_ENTRY_SYMBOL, PLUGIN_WORDS_DIRECTORY, point_runs_at};
use weivel_rust::context::{HostLog, LogRecord};
use weivel_rust::program::{RunHostOptions, RunningHost, start_host};

use crate::support;

const SECRET_VARIABLE: &str = "WEIVEL_BENCHMARK_CROSS_PROCESS_SECRET";
const SECRET_LENGTH: usize = 32;
const RECORD_BOUND: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(20);
/// One row's repetitions in nanoseconds, as a program printed them.
type Repetitions = Vec<f64>;

fn fastest(repetitions: &[f64]) -> f64 {
    repetitions.iter().copied().fold(f64::INFINITY, f64::min)
}

fn kit_program() -> PathBuf {
    support::native_file(&format!(
        "cross-process/weivel-benchmark-cross-process{EXE_SUFFIX}"
    ))
}

/// The declaration of every contract the probe library describes, the standard's own.
fn probe_declaration() -> Result<String, String> {
    let path = support::repository_root().join("siblings/standard/test/wire/library.json");
    fs::read_to_string(&path)
        .map_err(|error| format!("{} could not be read: {error}", path.display()))
}

fn probe_library() -> PathBuf {
    support::shared_library("weivel_standard_wire_probe")
}

fn plugins_library() -> PathBuf {
    support::shared_library("weivel_test_plugins")
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// A secret of printable characters, so the plan's text and the kit's hex name the same 32 bytes.
fn fresh_secret() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let state = RandomState::new();
    (0..SECRET_LENGTH)
        .map(|at| ALPHABET[(state.hash_one(at) % ALPHABET.len() as u64) as usize] as char)
        .collect()
}

fn hex_of(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

/// Where one run lays itself out, the endpoint it crosses at and the secret both ends prove.
struct EngineRun {
    directory: PathBuf,
    sockets: Option<PathBuf>,
    endpoint: String,
    secret: String,
}

impl EngineRun {
    fn new(name: &str) -> Result<EngineRun, String> {
        let unique = format!("{}-{name}", std::process::id());
        let directory = std::env::temp_dir().join(format!("weivel-rust-engine-{unique}"));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(directory.join(PLUGIN_WORDS_DIRECTORY))
            .map_err(|error| format!("{} could not be made: {error}", directory.display()))?;
        let sockets = (!cfg!(windows)).then(|| PathBuf::from(format!("/tmp/we-{unique}")));
        let endpoint = match &sockets {
            Some(sockets) => {
                make_private_directory(sockets)?;
                slashed(&sockets.join("probe"))
            }
            None => format!(r"\\.\pipe\weivel-rust-engine-{unique}"),
        };
        Ok(EngineRun {
            directory,
            sockets,
            endpoint,
            secret: fresh_secret(),
        })
    }

    fn write(&self, relative: &str, text: &str) -> Result<(), String> {
        let path = self.directory.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("{} could not be made: {error}", parent.display()))?;
        }
        fs::write(&path, text)
            .map_err(|error| format!("{} could not be written: {error}", path.display()))
    }

    fn kit_command(&self, mode: &str) -> Command {
        let mut command = Command::new(kit_program());
        command
            .args([mode, &self.endpoint])
            .env(SECRET_VARIABLE, hex_of(&self.secret))
            .stdin(Stdio::null());
        command
    }

    fn record(&self) -> Vec<String> {
        fs::read_to_string(self.directory.join("record.txt"))
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Waits until the record holds a line starting `prefix`, and answers the record then.
    fn await_record(&self, prefix: &str) -> Result<Vec<String>, String> {
        let started = Instant::now();
        loop {
            let record = self.record();
            if record.iter().any(|line| line.starts_with(prefix)) {
                return Ok(record);
            }
            if started.elapsed() > RECORD_BOUND {
                return Err(format!(
                    "the run's record never held {prefix:?}: {record:?}"
                ));
            }
            std::thread::sleep(POLL);
        }
    }
}

impl Drop for EngineRun {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
        if let Some(sockets) = &self.sockets {
            let _ = fs::remove_dir_all(sockets);
        }
    }
}

fn make_private_directory(directory: &Path) -> Result<(), String> {
    let _ = fs::remove_dir_all(directory);
    fs::create_dir_all(directory)
        .map_err(|error| format!("{} could not be made: {error}", directory.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).map_err(|error| {
            format!("{} could not be kept private: {error}", directory.display())
        })?;
    }
    Ok(())
}

/// One plugin of a run: its name, the capabilities its manifest provides and consumes, and its `probe` word.
struct EnginePlugin {
    name: &'static str,
    provides: &'static [&'static str],
    consumes: &'static [&'static str],
    probe: &'static str,
}

fn json_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\"))
}

fn json_texts(texts: &[&str]) -> String {
    let quoted: Vec<String> = texts.iter().map(|text| format!("\"{text}\"")).collect();
    format!("[{}]", quoted.join(", "))
}

fn manifest_of(plugin: &EnginePlugin) -> String {
    let capabilities: String = plugin
        .provides
        .iter()
        .chain(plugin.consumes)
        .map(|id| format!(r#", "{id}": 1"#))
        .collect();
    format!(
        r#"{{ "contracts": {{ "weivel.rust": 1, "weivel.config": 1, "weivel.secrets": 1, "weivel.paths": 1, "weivel.log": 1{capabilities} }},
  "importName": "{}", "language": "rust", "entry": "{DLL_PREFIX}weivel_test_plugins{DLL_SUFFIX}",
  "services": {{ "consumes": ["weivel.config", "weivel.secrets", "weivel.paths", "weivel.log"] }},
  "capabilities": {{ "provides": {}, "consumes": {} }} }}"#,
        plugin.name,
        json_texts(plugin.provides),
        json_texts(plugin.consumes)
    )
}

fn words_of(plugin: &EnginePlugin) -> String {
    format!(
        r#"{{ "probe": "{}", "probeLibrary": "{}" }}"#,
        plugin.probe,
        slashed(&probe_library())
    )
}

/// `stub-host.json` serving the plugin, the probe library publishing both contracts, and `crossing`, an `exports` or
/// `imports` member.
fn plan_of(run: &EngineRun, plugin: &EnginePlugin, crossing: &str) -> String {
    format!(
        r#"{{ "mode": "serve",
  "libraries": [{{ "binary": "{}", "declaration": "{}" }}],
  "plugins": [{{ "name": "{name}", "directory": "{name}", "manifest": "{name}/manifest.json", "scope": true, "entry": "{}" }}],
  {crossing} }}"#,
        slashed(&probe_library()),
        slashed(&run.directory.join("probe-contracts.json")),
        slashed(&plugins_library()),
        name = plugin.name,
    )
}

fn lay_out(run: &EngineRun, plugin: &EnginePlugin, crossing: &str) -> Result<(), String> {
    run.write("probe-contracts.json", &probe_declaration()?)?;
    run.write(
        &format!("{}/manifest.json", plugin.name),
        &manifest_of(plugin),
    )?;
    run.write(
        &format!("{PLUGIN_WORDS_DIRECTORY}/{}.json", plugin.name),
        &words_of(plugin),
    )?;
    run.write("stub-host.json", &plan_of(run, plugin, crossing))
}

/// Writes what the host logs to standard error, so a run that fails says why.
struct ErrorLog;

impl HostLog for ErrorLog {
    fn write(&self, record: &LogRecord) {
        eprintln!(
            "weivel-benchmark-engine log {}: {}",
            record.plugin.as_deref().unwrap_or("host"),
            record.text
        );
    }
}

fn start(run: &EngineRun) -> RunningHost {
    let mut options = RunHostOptions::new(
        support::stub_host_library(),
        support::shared_library("weivel_core"),
        support::shared_library("weivel_standard"),
    );
    options.arguments = vec![run.directory.to_string_lossy().into_owned()];
    options.entry_symbol = Some(HOST_VECTOR_ENTRY_SYMBOL.to_owned());
    options.log = Some(std::sync::Arc::new(ErrorLog));
    start_host(options)
}

/// Runs the plugin in the crate's host over `crossing` while `measure` runs, then stops the host and answers what
/// `measure` answered, failing a host that did not exit 0.
fn while_hosting<T>(
    run: &EngineRun,
    plugin: &EnginePlugin,
    crossing: &str,
    measure: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    lay_out(run, plugin, crossing)?;
    let _pointer = point_runs_at(&support::shared_library("weivel_standard"), &run.directory)
        .map_err(|failure| format!("the run could not be pointed at: {failure}"))?;
    let host = start(run);
    let measured = measure();
    let exit = host.stop().wait();
    let measured =
        measured.map_err(|why| format!("{why}; the run's record: {:?}", run.record()))?;
    if exit != 0 {
        return Err(format!("the host exited {exit}: {:?}", run.record()));
    }
    Ok(measured)
}

/// Every `<row> <number>` and `repetitions <row> <number>...` line a kit program printed.
fn printed_rows(output: &Output) -> Result<BTreeMap<String, Repetitions>, String> {
    if !output.status.success() {
        return Err(format!(
            "the kit's program exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let mut rows = BTreeMap::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split(' ');
        if fields.next() != Some("repetitions") {
            continue;
        }
        let Some(row) = fields.next() else { continue };
        let values: Result<Repetitions, _> = fields.map(str::parse::<f64>).collect();
        let values =
            values.map_err(|error| format!("{line:?} is not a row of numbers: {error}"))?;
        rows.insert(row.to_owned(), values);
    }
    Ok(rows)
}

fn row(rows: &BTreeMap<String, Repetitions>, name: &str) -> Result<Repetitions, String> {
    rows.get(name)
        .cloned()
        .ok_or_else(|| format!("the kit's program printed no repetitions of {name}"))
}

fn run_kit(command: &mut Command) -> Result<BTreeMap<String, Repetitions>, String> {
    let output = command
        .output()
        .map_err(|error| format!("the kit's program could not be run: {error}"))?;
    printed_rows(&output)
}

/// The kit's C to C rows the language's rows are over.
struct KitRows {
    round_trip: Repetitions,
    callback: Repetitions,
}

fn kit_rows() -> Result<KitRows, String> {
    let rows = run_kit(Command::new(kit_program()).arg("measure"))?;
    Ok(KitRows {
        round_trip: row(&rows, "engine-round-trip-64")?,
        callback: row(&rows, "engine-callback")?,
    })
}

/// The stand-in's repetitions a `stand-in` line of the record carries.
fn stand_in_repetitions(record: &[String]) -> Result<Repetitions, String> {
    let line = record
        .iter()
        .find_map(|line| line.split("\"stand-in ").nth(1))
        .ok_or_else(|| format!("the plugin logged no stand-in timing: {record:?}"))?;
    line.trim_end_matches('"')
        .split(' ')
        .map(|value| {
            value
                .parse::<f64>()
                .map_err(|error| format!("{line:?}: {error}"))
        })
        .collect()
}

#[cfg(windows)]
fn is_listening(endpoint: &str) -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn WaitNamedPipeW(name: *const u16, milliseconds: u32) -> i32;
    }
    let name: Vec<u16> = endpoint.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name; waiting takes no instance of the pipe, so the server's one accept stays free.
    unsafe { WaitNamedPipeW(name.as_ptr(), 1) != 0 }
}

#[cfg(unix)]
fn is_listening(endpoint: &str) -> bool {
    Path::new(endpoint).exists()
}

/// Waits until the kit's server listens, since the host connects to each import once, as it starts.
fn await_listening(endpoint: &str) -> Result<(), String> {
    let started = Instant::now();
    while !is_listening(endpoint) {
        if started.elapsed() > RECORD_BOUND {
            return Err(format!("the kit's server never listened at {endpoint}"));
        }
        std::thread::sleep(POLL);
    }
    std::thread::sleep(POLL);
    Ok(())
}

fn wait_for_server(mut server: Child) -> Result<(), String> {
    let status = server
        .wait()
        .map_err(|error| format!("the kit's server was lost: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the kit's server exited {status}"))
    }
}

/// `scalars` timed in a plugin of the crate's host through the stand-in of the kit's `serve-engine` probe.
fn stand_in() -> Result<Repetitions, String> {
    let run = EngineRun::new("stand-in")?;
    let mut server = run
        .kit_command("serve-engine")
        .spawn()
        .map_err(|error| format!("the kit's server could not be started: {error}"))?;
    let plugin = EnginePlugin {
        name: "beta",
        provides: &[],
        consumes: &["wire.probe"],
        probe: "standIn",
    };
    let crossing = format!(
        r#""imports": [{{ "endpoint": {}, "secret": "{}" }}]"#,
        json_text(&run.endpoint),
        run.secret
    );
    if let Err(why) = await_listening(&run.endpoint) {
        let _ = server.kill();
        return Err(why);
    }
    let timed = while_hosting(&run, &plugin, &crossing, || {
        run.await_record("started ")
            .and_then(|record| stand_in_repetitions(&record))
    });
    let served = wait_for_server(server);
    let timed = timed?;
    served.map(|()| timed)
}

/// The kit's `call` mode run against the plugin's export from the crate's host.
fn called(
    name: &'static str,
    provides: &'static [&'static str],
    probe: &'static str,
) -> Result<BTreeMap<String, Repetitions>, String> {
    let run = EngineRun::new(name)?;
    let plugin = EnginePlugin {
        name: "alpha",
        provides,
        consumes: &[],
        probe,
    };
    let crossing = format!(
        r#""exports": [{{ "capabilities": {}, "endpoint": {}, "secret": "{}" }}]"#,
        json_texts(provides),
        json_text(&run.endpoint),
        run.secret
    );
    while_hosting(&run, &plugin, &crossing, || {
        run.await_record("tick ")?;
        run_kit(&mut run.kit_command("call"))
    })
}

/// One engine row: its repetitions and the kit row's it is over.
pub struct EngineRow {
    pub name: &'static str,
    pub repetitions: Repetitions,
    pub over: Repetitions,
}

impl EngineRow {
    pub fn ratio(&self) -> f64 {
        self.nanoseconds() / self.over_nanoseconds()
    }

    pub fn over_nanoseconds(&self) -> f64 {
        fastest(&self.over)
    }

    pub fn nanoseconds(&self) -> f64 {
        fastest(&self.repetitions)
    }
}

/// One engine row as measured, or why it could not be.
pub type MeasuredRow = (&'static str, Result<EngineRow, String>);

/// The row `name` of `repetitions` over `over`, or why either is missing.
fn engine_row(
    name: &'static str,
    repetitions: Result<Repetitions, String>,
    over: &Result<Repetitions, String>,
) -> MeasuredRow {
    let measured = over.clone().and_then(|over| {
        repetitions.map(|repetitions| EngineRow {
            name,
            repetitions,
            over,
        })
    });
    (name, measured)
}

/// The row `row` a run of the kit's `call` mode printed, or why the run printed none.
fn called_row(
    run: &Result<BTreeMap<String, Repetitions>, String>,
    row_name: &str,
) -> Result<Repetitions, String> {
    run.as_ref()
        .map_err(Clone::clone)
        .and_then(|rows| row(rows, row_name))
}

/// Measures the kit's rows, then each of the crate's on its own, answering every row, one that failed with why, so a
/// failing row neither hides nor stops the others.
pub fn measure_engine_rows() -> Vec<MeasuredRow> {
    let kit = kit_rows();
    let round_trip = kit
        .as_ref()
        .map(|kit| kit.round_trip.clone())
        .map_err(Clone::clone);
    let callback = kit
        .as_ref()
        .map(|kit| kit.callback.clone())
        .map_err(Clone::clone);
    let run = called("run", &["wire.probe", "wire.takes-definition"], "c");
    let served = called("serve", &["wire.probe"], "methods");
    let stand_in = stand_in();
    vec![
        engine_row("engine-stand-in", stand_in, &round_trip),
        engine_row(
            "engine-run",
            called_row(&run, "call-round-trip-64"),
            &round_trip,
        ),
        engine_row(
            "engine-serve",
            called_row(&served, "call-round-trip-64"),
            &round_trip,
        ),
        engine_row(
            "engine-callback",
            called_row(&run, "call-callback"),
            &callback,
        ),
    ]
}
