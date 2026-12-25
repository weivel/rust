//! Operations taking more parameters than any fixed set of typed calls covered, called through a definition bound from
//! the standard's wire `probe` contract: `scalars` takes eleven, `find` eight, so every parameter past the registers
//! and every `double` among them reaches the C provider where its description says.

use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;

use weivel_rust::host::{BoundDefinition, DescribedAnswer, Inputs, Value};

use crate::support::{description_of, shared_library, standard_contracts_reader};

const STATUS_OK: i32 = 0;
const STATUS_REFUSED: i32 = 3;
const KEPT: &CStr = c"kept";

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

type Find = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const *const c_char,
    usize,
    *const u8,
    usize,
    *mut *const c_char,
    *mut c_void,
) -> i32;

/// An operation these tests never call, answering REFUSED whatever it is handed.
type NotCalled = unsafe extern "C" fn() -> i32;

/// `probe` as `test/wire/probe.h` lays it out.
#[repr(C)]
struct WireProbe {
    size: u32,
    context: *mut c_void,
    reflect: Option<NotCalled>,
    tree: Option<NotCalled>,
    find: Option<Find>,
    scalars: Option<Scalars>,
    open: Option<NotCalled>,
    step: Option<NotCalled>,
    outline: Option<NotCalled>,
    release_reflection: Option<NotCalled>,
    release_tree: Option<NotCalled>,
    release_outline: Option<NotCalled>,
    release_cursor: Option<NotCalled>,
    release_refusal: Option<NotCalled>,
}

unsafe extern "C" fn not_called() -> i32 {
    STATUS_REFUSED
}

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
    // SAFETY: the caller hands every answer's place, as the contract requires.
    unsafe {
        *inverted = !flags;
        *doubled = big.wrapping_mul(2);
        *negated = delta.wrapping_neg();
        *half = ratio / 2.0;
        *grown = amount + 1;
    }
    STATUS_OK
}

/// Answers the text it keeps when `key` is among `keys` and `bytes` are `length` long, and refuses otherwise.
unsafe extern "C" fn find(
    _context: *mut c_void,
    key: *const c_char,
    keys: *const *const c_char,
    key_count: usize,
    bytes: *const u8,
    length: usize,
    found: *mut *const c_char,
    _refusal: *mut c_void,
) -> i32 {
    // SAFETY: the caller hands `key_count` texts at `keys`, `length` bytes at `bytes`, and the answer's place.
    unsafe {
        let key = CStr::from_ptr(key);
        let keys = std::slice::from_raw_parts(keys, key_count);
        let bytes = std::slice::from_raw_parts(bytes, length);
        let listed = keys.iter().any(|listed| CStr::from_ptr(*listed) == key);
        if !listed || bytes != [7, 8, 9] {
            return STATUS_REFUSED;
        }
        *found = KEPT.as_ptr();
    }
    STATUS_OK
}

fn probe_address() -> usize {
    static ADDRESS: OnceLock<usize> = OnceLock::new();
    *ADDRESS.get_or_init(|| {
        let not_called = Some(not_called as NotCalled);
        let probe = WireProbe {
            size: size_of::<WireProbe>() as u32,
            context: std::ptr::null_mut(),
            reflect: not_called,
            tree: not_called,
            find: Some(find),
            scalars: Some(scalars),
            open: not_called,
            step: not_called,
            outline: not_called,
            release_reflection: not_called,
            release_tree: not_called,
            release_outline: not_called,
            release_cursor: not_called,
            release_refusal: not_called,
        };
        Box::into_raw(Box::new(probe)) as usize
    })
}

fn bound_probe() -> BoundDefinition {
    drop(standard_contracts_reader());
    let description = description_of(
        &shared_library("weivel_standard_wire_probe"),
        "wire_probe_description",
    )
    .expect("the probe library describes the probe");
    // SAFETY: the probe is a leaked static laid out as the description says, and the description is the library's,
    // kept loaded for the process.
    unsafe { BoundDefinition::bind(probe_address() as *const c_void, description) }
        .expect("the probe binds")
}

fn answered(answer: DescribedAnswer, name: &str) -> Value {
    let DescribedAnswer::Answered(answers) = answer else {
        panic!("the probe answered NONE");
    };
    answers
        .values()
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("the probe answered no {name}"))
}

#[test]
fn an_operation_of_eleven_parameters_takes_and_answers_each_scalar() {
    let inputs = Inputs::from([
        ("flags".to_owned(), Value::U32(0x0F0F_0F0F)),
        ("big".to_owned(), Value::U64(1 << 40)),
        ("delta".to_owned(), Value::I64(-12)),
        ("ratio".to_owned(), Value::F64(5.5)),
        ("amount".to_owned(), Value::Size(41)),
    ]);
    let answer = bound_probe()
        .call("scalars", &inputs)
        .expect("scalars answers");
    let DescribedAnswer::Answered(answers) = answer else {
        panic!("scalars answered NONE");
    };
    let values = answers.values();
    assert_eq!(values.get("inverted"), Some(&Value::U32(0xF0F0_F0F0)));
    assert_eq!(values.get("doubled"), Some(&Value::U64(1 << 41)));
    assert_eq!(values.get("negated"), Some(&Value::I64(12)));
    assert_eq!(values.get("half"), Some(&Value::F64(2.75)));
    assert_eq!(values.get("grown"), Some(&Value::Size(42)));
}

#[test]
fn an_operation_of_eight_parameters_takes_texts_and_bytes_past_the_registers() {
    let inputs = Inputs::from([
        ("key".to_owned(), Value::Text(Some("b".to_owned()))),
        (
            "keys".to_owned(),
            Value::Texts(vec![Some("a".to_owned()), Some("b".to_owned())]),
        ),
        ("bytes".to_owned(), Value::Bytes(vec![7, 8, 9])),
    ]);
    let answer = bound_probe().call("find", &inputs).expect("find answers");
    assert_eq!(
        answered(answer, "found"),
        Value::Text(Some("kept".to_owned()))
    );
}
