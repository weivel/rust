//! A [`Methods`] object served a contract's calls laid out in C memory, as the standard's wire engine hands a
//! HOST_NATIVE provider each call: one pointer per parameter after the context, each at that parameter's value, an
//! answer's value a pointer to an empty place the provider fills. The method of the operation's name is handed a
//! record of the inputs by name and answers a record of the answers by name, so a `Methods` written for the contract
//! in process serves it across unchanged.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, Mutex};

use super::abi::{
    KIND_F64, KIND_HANDLE, KIND_I64, KIND_POINTER, KIND_SIZE, KIND_TEXT, KIND_U32, KIND_U64,
    ROLE_ANSWER, ROLE_INPUT, ROLE_REFUSAL,
};
use super::definition::Binding;
use super::described::{Member, Operation, Parameter};
use super::memory::text_at;
use super::reader;
use super::value::Tree;
use crate::host::Methods;

/// A refusal's member a refused method's text is written to.
const REFUSAL_DETAIL: &str = "detail";
const STATUS_OK: u32 = 0;
const STATUS_REFUSED: u32 = 3;

/// Texts written into answered memory, kept until the RELEASE record naming the place they were written to, and each
/// handle answered with a release, under the handle, with no texts; each place's oldest first, since the engine may
/// hand the same place again once it freed the first.
#[derive(Default)]
struct Written {
    by_place: BTreeMap<usize, VecDeque<Vec<CString>>>,
}

/// A contract's description, bound to serve a `Methods` object's calls in C memory.
pub(crate) struct NativeContract {
    binding: Arc<Binding>,
    written: Mutex<Written>,
}

/// What became of one served call: the `weivel_status` to answer it with.
pub(crate) type ServedStatus = u32;

/// A method's answer read as a record, or nothing.
fn answers_of(answer: Option<Tree>) -> Result<Vec<(String, Tree)>, String> {
    match answer {
        None | Some(Tree::Null) => Ok(Vec::new()),
        Some(Tree::Record(members)) => Ok(members),
        Some(_) => {
            Err("the method answered no record of the operation's answers by name".to_owned())
        }
    }
}

fn find<'a>(members: &'a [(String, Tree)], name: &str) -> Option<&'a Tree> {
    members
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

fn number(tree: &Tree, name: &str) -> Result<f64, String> {
    match tree {
        Tree::Number(number) => Ok(*number),
        Tree::Boolean(flag) => Ok(f64::from(u8::from(*flag))),
        _ => Err(format!("the answer {name} is no number")),
    }
}

impl NativeContract {
    /// Binds the contract `description` describes.
    ///
    /// # Safety
    /// `description` is a `const weivel_standard_description *` the standard's check passed, which outlives the
    /// contract.
    pub(crate) unsafe fn of(description: usize) -> Result<NativeContract, String> {
        // SAFETY: as the caller promised.
        let read = unsafe { reader::read(description) }
            .map_err(|unreadable| format!("the contract cannot be read: {unreadable:?}"))?;
        Ok(NativeContract {
            binding: Binding::new(read)?,
            written: Mutex::new(Written::default()),
        })
    }

    fn operation(&self, index: u32) -> Option<&Operation> {
        self.binding.description().operations.get(index as usize)
    }

    /// Calls the method of `methods` the operation at `operation` names with the inputs `native` holds, and writes what
    /// it answered where the answers' pointers point: OK with its answers, REFUSED with its failure as the refusal's
    /// detail, and REFUSED for an operation the object does not offer or a value it cannot carry.
    ///
    /// # Safety
    /// `native` is a SERVE record's native arguments for the operation, the engine's until the call is answered.
    pub(crate) unsafe fn serve(
        &self,
        methods: &Methods,
        operation: u32,
        native: *const *mut c_void,
    ) -> ServedStatus {
        let Some(operation) = self.operation(operation) else {
            return STATUS_REFUSED;
        };
        let parameters = &operation.parameters[1.min(operation.parameters.len())..];
        // SAFETY: as the caller promised, one pointer per parameter after the context.
        let places: Vec<*mut c_void> = (0..parameters.len())
            .map(|at| unsafe { *native.add(at) })
            .collect();
        // SAFETY: each place holds its parameter's value.
        let inputs = match unsafe { inputs_of(parameters, &places) } {
            Ok(inputs) => inputs,
            Err(detail) => return self.refuse(parameters, &places, &detail),
        };
        let answered = methods
            .call(&operation.name, Some(&Tree::Record(inputs)))
            .unwrap_or_else(|| Err(format!("the provider offers no {}", operation.name)));
        match answered.and_then(answers_of) {
            // SAFETY: each answer's place is an empty place of its kind.
            Ok(answers) => match unsafe { self.write_answers(parameters, &places, &answers) } {
                Ok(()) => STATUS_OK,
                Err(detail) => self.refuse(parameters, &places, &detail),
            },
            Err(detail) => self.refuse(parameters, &places, &detail),
        }
    }

    /// Ends what a call of this contract answered at `released`: the texts written there, or, for a handle the method
    /// answered, the method of the release's name handed the handle under its parameter's name. Answers whether this
    /// contract answered there, since a provider of several capabilities is offered each release by every one.
    pub(crate) fn release(&self, methods: &Methods, operation: u32, released: u64) -> bool {
        let kept = {
            let mut written = self
                .written
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let place = released as usize;
            let kept = written
                .by_place
                .get_mut(&place)
                .and_then(VecDeque::pop_front);
            if written.by_place.get(&place).is_some_and(VecDeque::is_empty) {
                written.by_place.remove(&place);
            }
            kept
        };
        let Some(kept) = kept else {
            return false;
        };
        if !kept.is_empty() {
            return true;
        }
        let Some(release) = self.operation(operation) else {
            return true;
        };
        let Some(parameter) = release.parameters.get(1) else {
            return true;
        };
        let handed = Tree::Record(vec![(
            parameter.name.to_string(),
            Tree::Number(released as f64),
        )]);
        let _ = methods.call(&release.name, Some(&handed));
        true
    }

    fn refuse(
        &self,
        parameters: &[Parameter],
        places: &[*mut c_void],
        detail: &str,
    ) -> ServedStatus {
        let refusal = parameters
            .iter()
            .zip(places)
            .find(|(parameter, _)| parameter.role == ROLE_REFUSAL);
        if let Some((parameter, place)) = refusal {
            // SAFETY: the refusal's value is a pointer to its empty struct.
            let block = unsafe { *place.cast::<usize>() };
            let members = vec![(REFUSAL_DETAIL.to_owned(), Tree::Text(detail.to_owned()))];
            // SAFETY: as above.
            let _ = unsafe { self.write_struct(parameter, block, &members) };
        }
        STATUS_REFUSED
    }

    /// # Safety
    /// Each answer's place holds a pointer to an empty place of its kind.
    unsafe fn write_answers(
        &self,
        parameters: &[Parameter],
        places: &[*mut c_void],
        answers: &[(String, Tree)],
    ) -> Result<(), String> {
        for (parameter, place) in parameters.iter().zip(places) {
            if parameter.role != ROLE_ANSWER {
                continue;
            }
            let Some(tree) = find(answers, &parameter.name) else {
                continue;
            };
            // SAFETY: as the caller promised.
            let block = unsafe { *place.cast::<usize>() };
            match parameter.kind {
                KIND_POINTER => {
                    let Tree::Record(members) = tree else {
                        return Err(format!("the answer {} is no record", parameter.name));
                    };
                    // SAFETY: as the caller promised.
                    unsafe { self.write_struct(parameter, block, members) }?;
                }
                KIND_TEXT => {
                    let Tree::Text(text) = tree else {
                        return Err(format!("the answer {} is no text", parameter.name));
                    };
                    let kept = CString::new(text.as_str())
                        .map_err(|_| format!("the answer {} holds a NUL", parameter.name))?;
                    // SAFETY: as the caller promised, a pointer's place.
                    unsafe { (block as *mut *const c_char).write(kept.as_ptr()) };
                    self.keep(block, vec![kept]);
                }
                kind => {
                    // SAFETY: as the caller promised, a scalar's or a handle's place.
                    unsafe { write_scalar(block, kind, number(tree, &parameter.name)?) }
                        .ok_or_else(|| {
                            format!("the answer {} is of a kind not served", parameter.name)
                        })?;
                    if kind == KIND_HANDLE && parameter.release.is_some() {
                        self.keep(number(tree, &parameter.name)? as usize, Vec::new());
                    }
                }
            }
        }
        Ok(())
    }

    /// # Safety
    /// `block` is an empty struct of the parameter's type.
    unsafe fn write_struct(
        &self,
        parameter: &Parameter,
        block: usize,
        members: &[(String, Tree)],
    ) -> Result<(), String> {
        let laid_out = self
            .binding
            .layouts()
            .laid_out(parameter.type_name.as_deref())
            .ok_or_else(|| format!("the answer {} is of no struct", parameter.name))?;
        let mut kept = Vec::new();
        for member in &laid_out.described.members {
            let Some(tree) = find(members, &member.name) else {
                continue;
            };
            // SAFETY: as the caller promised.
            unsafe { write_member(block, member, tree, &mut kept) }?;
        }
        if !kept.is_empty() {
            self.keep(block, kept);
        }
        Ok(())
    }

    fn keep(&self, place: usize, texts: Vec<CString>) {
        self.written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .by_place
            .entry(place)
            .or_default()
            .push_back(texts);
    }
}

/// # Safety
/// `block` is a struct holding `member` at its offset.
unsafe fn write_member(
    block: usize,
    member: &Member,
    tree: &Tree,
    kept: &mut Vec<CString>,
) -> Result<(), String> {
    let place = block + member.offset;
    if member.kind == KIND_TEXT {
        let Tree::Text(text) = tree else {
            return Err(format!("the member {} is no text", member.name));
        };
        let text = CString::new(text.as_str())
            .map_err(|_| format!("the member {} holds a NUL", member.name))?;
        // SAFETY: as the caller promised, a pointer's place.
        unsafe { (place as *mut *const c_char).write(text.as_ptr()) };
        kept.push(text);
        return Ok(());
    }
    // SAFETY: as the caller promised.
    unsafe { write_scalar(place, member.kind, number(tree, &member.name)?) }
        .ok_or_else(|| format!("the member {} is of a kind not served", member.name))
}

/// Writes `value` as `kind` at `place`; `None` for a kind that is no scalar or handle.
///
/// # Safety
/// `place` holds a value of `kind`.
unsafe fn write_scalar(place: usize, kind: u32, value: f64) -> Option<()> {
    // SAFETY: as the caller promised.
    unsafe {
        match kind {
            KIND_U32 => (place as *mut u32).write_unaligned(value as u32),
            KIND_U64 | KIND_HANDLE => (place as *mut u64).write_unaligned(value as u64),
            KIND_I64 => (place as *mut i64).write_unaligned(value as i64),
            KIND_SIZE => (place as *mut usize).write_unaligned(value as usize),
            KIND_F64 => (place as *mut f64).write_unaligned(value),
            _ => return None,
        }
    }
    Some(())
}

/// The inputs by name, a handle as the number it answered.
///
/// # Safety
/// Each place holds its parameter's value.
unsafe fn inputs_of(
    parameters: &[Parameter],
    places: &[*mut c_void],
) -> Result<Vec<(String, Tree)>, String> {
    let mut inputs = Vec::new();
    for (parameter, place) in parameters.iter().zip(places) {
        if parameter.role != ROLE_INPUT {
            continue;
        }
        let place = *place as usize;
        // SAFETY: as the caller promised.
        let value = unsafe {
            match parameter.kind {
                KIND_U32 => Tree::Number(f64::from((place as *const u32).read_unaligned())),
                KIND_U64 | KIND_HANDLE => {
                    Tree::Number((place as *const u64).read_unaligned() as f64)
                }
                KIND_I64 => Tree::Number((place as *const i64).read_unaligned() as f64),
                KIND_SIZE => Tree::Number((place as *const usize).read_unaligned() as f64),
                KIND_F64 => Tree::Number((place as *const f64).read_unaligned()),
                KIND_TEXT => match text_at((place as *const usize).read_unaligned())? {
                    Some(text) => Tree::Text(text),
                    None => Tree::Null,
                },
                _ => {
                    return Err(format!(
                        "the input {} is of a kind a Rust provider is not yet served across",
                        parameter.name
                    ));
                }
            }
        };
        inputs.push((parameter.name.to_string(), value));
    }
    Ok(inputs)
}
