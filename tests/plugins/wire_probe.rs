//! The standard's wire `probe` and `takes` contracts as the engine benchmarks provide and call them: C providers of
//! both, a `Methods` provider of the probe, and a C caller timing `scalars` through a stand-in, each chosen by a
//! plugin's `probe` word.

use std::ffi::{CString, c_char, c_void};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use weivel_rust::context::Context;
use weivel_rust::host::{BoundDefinition, Methods, Tree};
use weivel_rust::standard::Json;

pub const PROBE_ID: &str = "wire.probe";
pub const TAKES_ID: &str = "wire.takes-definition";

const STATUS_OK: i32 = 0;
const STATUS_REFUSED: i32 = 3;
const REPETITIONS: usize = 5;
const WARMUP_CALLS: u32 = 200;
const TIMED_CALLS: usize = 2000;
const MIRROR_BOUND: std::time::Duration = std::time::Duration::from_secs(10);
const MIRROR_POLL: std::time::Duration = std::time::Duration::from_millis(5);

type Scalars = unsafe extern "C" fn(
    *mut c_void,
    u32,
    u64,
    i64,
    f64,
    usize,
    *mut u32,
    *mut u64,
    *mut i64,
    *mut f64,
    *mut usize,
) -> i32;

/// An operation the benchmarks never call, answering REFUSED whatever it is handed.
type NotMeasured = unsafe extern "C" fn() -> i32;

/// `probe` as `test/wire/probe.h` lays it out.
#[repr(C)]
struct WireProbe {
    size: u32,
    context: *mut c_void,
    reflect: Option<NotMeasured>,
    tree: Option<NotMeasured>,
    find: Option<NotMeasured>,
    scalars: Option<Scalars>,
    open: Option<NotMeasured>,
    step: Option<NotMeasured>,
    outline: Option<NotMeasured>,
    release_reflection: Option<NotMeasured>,
    release_tree: Option<NotMeasured>,
    release_outline: Option<NotMeasured>,
    release_cursor: Option<NotMeasured>,
    release_refusal: Option<NotMeasured>,
}

unsafe extern "C" fn not_measured() -> i32 {
    STATUS_REFUSED
}

/// Answers each scalar as the kit's own C provider does.
unsafe extern "C" fn scalars(
    _context: *mut c_void,
    flags: u32,
    big: u64,
    delta: i64,
    ratio: f64,
    amount: usize,
    inverted: *mut u32,
    doubled: *mut u64,
    negated: *mut i64,
    half: *mut f64,
    grown: *mut usize,
) -> i32 {
    // SAFETY: the engine hands every answer's place, as the contract requires.
    unsafe {
        *inverted = !flags;
        *doubled = big.wrapping_mul(2);
        *negated = delta.wrapping_neg();
        *half = ratio / 2.0;
        *grown = amount + 1;
    }
    STATUS_OK
}

fn c_probe() -> WireProbe {
    let refused = Some(not_measured as NotMeasured);
    WireProbe {
        size: size_of::<WireProbe>() as u32,
        context: std::ptr::null_mut(),
        reflect: refused,
        tree: refused,
        find: refused,
        scalars: Some(scalars),
        open: refused,
        step: refused,
        outline: refused,
        release_reflection: refused,
        release_tree: refused,
        release_outline: refused,
        release_cursor: refused,
        release_refusal: refused,
    }
}

type Hear = unsafe extern "C" fn(*mut c_void, u64) -> i32;

/// `listener` as `test/wire/kinds.h` lays it out.
#[repr(C)]
struct WireListener {
    size: u32,
    context: *mut c_void,
    hear: Option<Hear>,
    wake: Option<NotMeasured>,
}

type Visit = unsafe extern "C" fn(*mut c_void, u64, *const WireListener) -> i32;

/// `takes_definition` as `test/wire/kinds.h` lays it out.
#[repr(C)]
struct WireTakes {
    size: u32,
    context: *mut c_void,
    subscribe: Option<NotMeasured>,
    visit: Option<Visit>,
}

/// Calls the visitor's `hear` once for each value, during the call, as the kit's own C `takes` does.
unsafe extern "C" fn visit(
    _context: *mut c_void,
    values: u64,
    visitor: *const WireListener,
) -> i32 {
    // SAFETY: the engine hands the stand-in of the caller's listener, live for the call.
    let visitor = unsafe { &*visitor };
    let Some(hear) = visitor.hear else {
        return STATUS_REFUSED;
    };
    for value in 0..values {
        // SAFETY: the listener's own operation and context.
        let status = unsafe { hear(visitor.context, value) };
        if status != STATUS_OK {
            return status;
        }
    }
    STATUS_OK
}

fn c_takes_address() -> usize {
    static ADDRESS: OnceLock<usize> = OnceLock::new();
    *ADDRESS.get_or_init(|| {
        let takes = WireTakes {
            size: size_of::<WireTakes>() as u32,
            context: std::ptr::null_mut(),
            subscribe: Some(not_measured as NotMeasured),
            visit: Some(visit),
        };
        Box::into_raw(Box::new(takes)) as usize
    })
}

/// The address of the one C probe this library provides, made once and never freed, as a C provider's static is.
fn c_probe_address() -> usize {
    static ADDRESS: OnceLock<usize> = OnceLock::new();
    *ADDRESS.get_or_init(|| Box::into_raw(Box::new(c_probe())) as usize)
}

#[cfg(windows)]
mod loader {
    use std::ffi::{c_char, c_void};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    pub fn symbol(path: &std::path::Path, name: *const c_char) -> *mut c_void {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: a NUL-terminated wide path and a NUL-terminated name; the library stays loaded for the process.
        unsafe {
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                return module;
            }
            GetProcAddress(module, name)
        }
    }
}

#[cfg(unix)]
mod loader {
    use std::ffi::{CString, c_char, c_int, c_void};

    const LOAD_NOW: c_int = 2;

    unsafe extern "C" {
        fn dlopen(file_name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    pub fn symbol(path: &std::path::Path, name: *const c_char) -> *mut c_void {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return std::ptr::null_mut();
        };
        // SAFETY: NUL-terminated texts; the library stays loaded for the process.
        unsafe {
            let module = dlopen(path.as_ptr(), LOAD_NOW);
            if module.is_null() {
                return module;
            }
            dlsym(module, name)
        }
    }
}

/// The description `symbol` of the library at `library` answers.
fn description_of(library: &Path, symbol: &str) -> Result<*const c_void, String> {
    let name = CString::new(symbol).expect("the name holds no NUL");
    let function = loader::symbol(library, name.as_ptr() as *const c_char);
    if function.is_null() {
        return Err(format!("{} answers no {symbol}", library.display()));
    }
    // SAFETY: the symbol is the standard's describe output, a function answering its description.
    let describe: unsafe extern "C" fn() -> *const c_void =
        unsafe { std::mem::transmute(function) };
    // SAFETY: as above.
    Ok(unsafe { describe() })
}

/// Binds this library's C definition at `address` by the description `symbol` answers, and provides it as `capability`.
fn provide_c(
    context: &Context,
    library: &Path,
    capability: &str,
    address: usize,
    symbol: &str,
) -> Result<(), String> {
    let description = description_of(library, symbol)?;
    // SAFETY: the definition is this library's static and the description the standard's own for it, which its check
    // passed when the program loaded the contract; both live as long as the process.
    let bound = unsafe { BoundDefinition::bind(address as *const c_void, description) }
        .map_err(|answer| format!("the C {capability} was not bound: {answer}"))?;
    context
        .provide(capability, std::sync::Arc::new(bound))
        .map_err(|answer| format!("the C {capability} was not provided: {answer}"))
}

/// Provides the C probe this library makes, bound from the description the probe library at `library` answers.
pub fn provide_c_probe(context: &Context, library: &Path) -> Result<(), String> {
    provide_c(
        context,
        library,
        PROBE_ID,
        c_probe_address(),
        "wire_probe_description",
    )
}

/// Provides a listener made in Rust, served from methods through the takes definition's nested description and bound
/// as a C caller sees it, under the capability `listener`.
pub fn provide_made_listener(context: &Context, library: &Path) -> Result<(), String> {
    let description = description_of(library, "wire_takes_definition_description")?;
    // SAFETY: as for `provide_c`.
    let takes = unsafe { BoundDefinition::bind(c_takes_address() as *const c_void, description) }
        .map_err(|answer| format!("the C takes was not bound: {answer}"))?;
    let methods = Methods::new()
        .with("hear", |_| Ok(Some(Tree::Record(Vec::new()))))
        .with("wake", |_| Ok(Some(Tree::Record(Vec::new()))));
    let made = takes
        .serve_nested("listener", methods)
        .and_then(|handed| handed.bound())
        .map_err(|refused| format!("the listener was not made: {refused}"))?;
    context
        .provide("listener", std::sync::Arc::new(made))
        .map_err(|answer| format!("the made listener was not provided: {answer}"))
}

fn provide_c_providers(context: &Context, library: &Path) -> Result<(), String> {
    provide_c_probe(context, library)?;
    provide_c(
        context,
        library,
        TAKES_ID,
        c_takes_address(),
        "wire_takes_definition_description",
    )
}

/// Waits for the probe's stand-in, since a mirror plugin's activation is started without the program waiting for it.
fn reached_probe(context: &Context) -> Result<BoundDefinition, String> {
    let started = Instant::now();
    loop {
        match stand_in_of(context) {
            Err(_) if started.elapsed() < MIRROR_BOUND => std::thread::sleep(MIRROR_POLL),
            reached => return reached,
        }
    }
}

fn stand_in_of(context: &Context) -> Result<BoundDefinition, String> {
    let found = context
        .implementations(PROBE_ID)
        .map_err(|answer| format!("the probe was not reached: {answer}"))?;
    let count = found.len();
    found
        .into_iter()
        .find_map(|object| object.downcast_ref::<BoundDefinition>().cloned())
        .ok_or_else(|| format!("no stand-in of the probe was reached among {count}"))
}

/// One `scalars` through the stand-in at `probe`, checked as the kit checks its answer.
fn call_scalars(probe: &WireProbe, flags: u32) -> bool {
    let (mut inverted, mut doubled, mut negated, mut half, mut grown) =
        (0u32, 0u64, 0i64, 0f64, 0usize);
    let Some(call) = probe.scalars else {
        return false;
    };
    // SAFETY: the stand-in's own operation, every answer's place handed.
    let status = unsafe {
        call(
            probe.context,
            flags,
            4,
            -7,
            9.0,
            2,
            &mut inverted,
            &mut doubled,
            &mut negated,
            &mut half,
            &mut grown,
        )
    };
    status == STATUS_OK
        && inverted == !flags
        && doubled == 8
        && negated == 7
        && half == 4.5
        && grown == 3
}

/// The median, by the nearest rank as the kit reads it, of one repetition's timed calls, in nanoseconds.
fn timed_median(probe: &WireProbe) -> Result<f64, String> {
    if !(0..WARMUP_CALLS).all(|flags| call_scalars(probe, flags)) {
        return Err("a warm-up call through the stand-in was not answered".to_owned());
    }
    let mut samples = Vec::with_capacity(TIMED_CALLS);
    for flags in 0..TIMED_CALLS as u32 {
        let started = Instant::now();
        let answered = call_scalars(probe, flags);
        samples.push(started.elapsed().as_nanos() as f64);
        if !answered {
            return Err("a timed call through the stand-in was not answered".to_owned());
        }
    }
    samples.sort_by(f64::total_cmp);
    Ok(samples[TIMED_CALLS.div_ceil(2) - 1])
}

/// Times `scalars` through the probe's stand-in from this host, REPETITIONS times, and answers the line logged.
fn time_stand_in(context: &Context) -> Result<String, String> {
    let bound = reached_probe(context)?;
    // SAFETY: a stand-in is the engine's probe struct, which lives while its mirror is active.
    let probe = unsafe { &*(bound.address() as *const WireProbe) };
    let mut line = "stand-in".to_owned();
    for _ in 0..REPETITIONS {
        line.push_str(&format!(" {:.0}", timed_median(probe)?));
    }
    Ok(line)
}

fn number_in(arguments: Option<&Tree>, name: &str) -> f64 {
    let Some(Tree::Record(members)) = arguments else {
        return f64::NAN;
    };
    match members.iter().find(|(member, _)| member == name) {
        Some((_, Tree::Number(number))) => *number,
        _ => f64::NAN,
    }
}

/// The probe's operations the benchmarks never call, which a provider must still offer.
const NOT_MEASURED: [&str; 6] = ["reflect", "tree", "find", "open", "step", "outline"];
const RELEASES: [&str; 5] = [
    "release_reflection",
    "release_tree",
    "release_outline",
    "release_cursor",
    "release_refusal",
];

/// The probe served from `Methods`: `scalars` answers each scalar as the C provider does, every other operation is
/// refused and every release frees nothing.
fn methods_probe() -> Methods {
    let refusing = NOT_MEASURED.iter().fold(Methods::new(), |methods, name| {
        methods.with(*name, |_| Err("not measured".to_owned()))
    });
    let releasing = RELEASES
        .iter()
        .fold(refusing, |methods, name| methods.with(*name, |_| Ok(None)));
    releasing.with("scalars", |arguments| {
        let answered = [
            (
                "inverted",
                f64::from(!(number_in(arguments, "flags") as u32)),
            ),
            ("doubled", number_in(arguments, "big") * 2.0),
            ("negated", -number_in(arguments, "delta")),
            ("half", number_in(arguments, "ratio") / 2.0),
            ("grown", number_in(arguments, "amount") + 1.0),
        ];
        Ok(Some(Tree::Record(
            answered
                .into_iter()
                .map(|(name, value)| (name.to_owned(), Tree::Number(value)))
                .collect(),
        )))
    })
}

/// What the plugin's `probe` word asks of its activation: `c` provides both contracts, `methods` the probe from
/// `Methods`, `standIn` times the stand-in and answers the line to log.
pub fn wire_probe_activation(
    context: &Context,
    words: &std::collections::BTreeMap<String, Json>,
) -> Result<Option<String>, String> {
    match words.get("probe").and_then(Json::as_text) {
        Some("c") => {
            let library = words
                .get("probeLibrary")
                .and_then(Json::as_text)
                .ok_or("a C probe names no probeLibrary")?;
            provide_c_providers(context, Path::new(library)).map(|()| None)
        }
        Some("methods") => context
            .provide(PROBE_ID, std::sync::Arc::new(methods_probe()))
            .map(|()| None)
            .map_err(|answer| format!("the Methods probe was not provided: {answer}")),
        Some("standIn") => time_stand_in(context).map(Some),
        Some(other) => Err(format!("no probe word {other}")),
        None => Ok(None),
    }
}
