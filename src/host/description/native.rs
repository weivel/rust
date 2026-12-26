//! A [`Methods`] object served a contract's calls laid out in C memory, as the standard's wire engine hands a
//! HOST_NATIVE provider each call: one pointer per parameter after the context, each at that parameter's value, an
//! answer's value a pointer to an empty place the provider fills. The method of the operation's name is handed a
//! record of the inputs by name and answers a record of the answers by name, so a `Methods` written for the contract
//! in process serves it across unchanged.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use super::abi::{
    KIND_ARRAY, KIND_BYTES, KIND_DEFINITION, KIND_F64, KIND_HANDLE, KIND_I64, KIND_POINTER,
    KIND_SIZE, KIND_STRUCT, KIND_TEXT, KIND_TEXTS, KIND_U32, KIND_U64, KIND_VALUE, RETURNS_STATUS,
    ROLE_ANSWER, ROLE_INPUT, ROLE_REFUSAL, ValueTree,
};
use super::definition::{Binding, Environment};
use super::described::{Operation, Parameter};
use super::holdings::{Holdings, Mapping};
use super::memory::Arena;
use super::read::{Answering, Reader};
use super::served::served;
use super::value::{Members, Tree, TreeDefinition, Value};
use super::write::Writer;
use crate::core::{STATUS_NONE, STATUS_OK, STATUS_OUTCOME_UNKNOWN, STATUS_REFUSED};
use crate::host::{MethodFailure, Methods};

/// A refusal's member a refused method's text is written to.
const REFUSAL_DETAIL: &str = "detail";

/// What was written into answered memory: the arena each place's answer lies in, kept until the RELEASE record naming
/// the place, and each handle answered with a release, under the handle, with no arena; each place's oldest first,
/// since the engine may hand the same place again once it freed the first. An answer whose operation names no release
/// for it is the provider's (`docs/descriptions.md`, "How long an answer lives"), so it is kept as long as the contract
/// is, once per equal answer (spec 9.3): an equal answer again is the same memory, so a definition in it is the same
/// pointer.
#[derive(Default)]
struct Written {
    by_place: BTreeMap<usize, VecDeque<Option<Arena>>>,
    unreleased: BTreeMap<UnreleasedKey, Unreleased>,
}

/// An answer with no release: its operation's name, its parameter's name and the answer's [`tree_key`].
type UnreleasedKey = (String, String, String);

/// An answer with no release, written once: the bytes its place was filled with, which point into the arena, and how
/// many it counts.
struct Unreleased {
    filled: Vec<u8>,
    count: usize,
    _arena: Arena,
    /// Held so a definition the key names by address lives, and no other takes its address.
    _answered: Tree,
}

/// A contract's description, bound to serve a `Methods` object's calls in C memory.
pub(crate) struct NativeContract {
    binding: Arc<Binding>,
    written: Mutex<Written>,
}

/// What became of one served call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ServedCall {
    /// The `weivel_status` to answer it with.
    pub(crate) status: i32,
    /// Why its outcome is unknown, which has no refusal to tell it.
    pub(crate) unknown: Option<String>,
}

impl ServedCall {
    fn answered(status: i32) -> ServedCall {
        ServedCall {
            status,
            unknown: None,
        }
    }

    /// The work may have been done, so its caller is not told that nothing happened.
    fn unknown(why: String) -> ServedCall {
        ServedCall {
            status: STATUS_OUTCOME_UNKNOWN,
            unknown: Some(why),
        }
    }
}

/// What reading a served call's inputs makes of a handle, the number its provider answered for it, and of a
/// definition, which is bound by the description the contract nests for it. A definition handed in is held by whoever
/// handed it, as the contract's rules for one say, so it is bound with no library behind it.
struct ServedInputs<'a> {
    binding: &'a Binding,
}

impl Answering for ServedInputs<'_> {
    fn handle(&mut self, pointer: usize, _type_name: &str, _release: Option<&str>) -> Value {
        Value::U64(pointer as u64)
    }

    fn definition(&mut self, pointer: usize, type_name: &str) -> Result<Value, String> {
        let nested = self.binding.nested(type_name).ok_or_else(|| {
            format!("the contract nests no description of the {type_name} it was handed")
        })?;
        let environment = Environment {
            mapping: Mapping::Unowned,
            holdings: Holdings::of_a_library(),
            scope: None,
        };
        nested.bind(pointer, environment).map(Value::Definition)
    }

    fn described_beside(&mut self, _definition: usize, _description: usize) -> Value {
        Value::NoValue
    }
}

/// A method's answer read as a record, or nothing.
fn answers_of(answer: Option<Tree>) -> Result<Vec<(String, Tree)>, String> {
    match answer {
        None => Ok(Vec::new()),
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

/// A value read from C memory as the tree a method is handed: a number for every scalar and handle, a list for texts,
/// bytes and arrays, a record for a struct, and null for what is none.
fn tree_of(value: Value) -> Tree {
    match value {
        Value::U32(number) => Tree::Number(f64::from(number)),
        Value::U64(number) => Tree::Number(number as f64),
        Value::I64(number) => Tree::Number(number as f64),
        Value::F64(number) => Tree::Number(number),
        Value::Size(number) => Tree::Number(number as f64),
        Value::Text(text) => text.map_or(Tree::Null, Tree::Text),
        Value::Texts(texts) => Tree::List(
            texts
                .into_iter()
                .map(|text| text.map_or(Tree::Null, Tree::Text))
                .collect(),
        ),
        Value::Bytes(bytes) => Tree::List(
            bytes
                .into_iter()
                .map(|byte| Tree::Number(f64::from(byte)))
                .collect(),
        ),
        Value::Array(items) => Tree::List(items.into_iter().map(tree_of).collect()),
        Value::Struct(members) => Tree::Record(
            members
                .iter()
                .map(|(name, value)| (name.to_owned(), tree_of(value.clone())))
                .collect(),
        ),
        Value::Tree(tree) => tree,
        Value::Definition(bound) => Tree::Definition(TreeDefinition::Bound(bound)),
        _ => Tree::Null,
    }
}

fn number(tree: &Tree, place: &str) -> Result<f64, String> {
    match tree {
        Tree::Number(number) => Ok(*number),
        Tree::Boolean(flag) => Ok(f64::from(u8::from(*flag))),
        _ => Err(format!("{place} is no number")),
    }
}

fn items<'a>(tree: &'a Tree, place: &str) -> Result<&'a [Tree], String> {
    match tree {
        Tree::List(items) => Ok(items),
        Tree::Null => Ok(&[]),
        _ => Err(format!("{place} is no list")),
    }
}

/// The value of `kind` a method's answer `tree` stands for, read by the contract's layouts; `None` for null where the
/// kind holds none.
fn value_of(
    binding: &Binding,
    tree: &Tree,
    kind: u32,
    element: u32,
    type_name: Option<&str>,
    place: &str,
) -> Result<Option<Value>, String> {
    if matches!(tree, Tree::Null) && kind != KIND_VALUE {
        return Ok(match kind {
            KIND_TEXT => Some(Value::Text(None)),
            _ => None,
        });
    }
    let value = match kind {
        KIND_U32 => Value::U32(number(tree, place)? as u32),
        KIND_U64 | KIND_HANDLE => Value::U64(number(tree, place)? as u64),
        KIND_I64 => Value::I64(number(tree, place)? as i64),
        KIND_F64 => Value::F64(number(tree, place)?),
        KIND_SIZE => Value::Size(number(tree, place)? as usize),
        KIND_TEXT => match tree {
            Tree::Text(text) => Value::Text(Some(text.clone())),
            _ => return Err(format!("{place} is no text")),
        },
        KIND_TEXTS => Value::Texts(
            items(tree, place)?
                .iter()
                .map(|item| match item {
                    Tree::Text(text) => Ok(Some(text.clone())),
                    Tree::Null => Ok(None),
                    _ => Err(format!("{place} holds an item that is no text")),
                })
                .collect::<Result<_, _>>()?,
        ),
        KIND_BYTES => Value::Bytes(
            items(tree, place)?
                .iter()
                .map(|item| number(item, place).map(|byte| byte as u8))
                .collect::<Result<_, _>>()?,
        ),
        KIND_VALUE => Value::Tree(tree.clone()),
        KIND_DEFINITION => definition_of(binding, tree, type_name, place)?,
        KIND_STRUCT => struct_of(binding, tree, type_name, place)?,
        KIND_POINTER => match value_of(binding, tree, element, 0, type_name, place)? {
            Some(value) => value,
            None => return Ok(None),
        },
        KIND_ARRAY => Value::Array(
            items(tree, place)?
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    value_of(
                        binding,
                        item,
                        element,
                        0,
                        type_name,
                        &format!("{place}[{index}]"),
                    )?
                    .ok_or_else(|| format!("{place}[{index}] is null"))
                })
                .collect::<Result<_, _>>()?,
        ),
        _ => {
            return Err(format!(
                "{place} is of a kind a Rust provider does not answer"
            ));
        }
    };
    Ok(Some(value))
}

/// The definition a method answered: one it got, crossing as itself, or methods, laid out as the definition the contract
/// nests for `type_name`.
fn definition_of(
    binding: &Binding,
    tree: &Tree,
    type_name: Option<&str>,
    place: &str,
) -> Result<Value, String> {
    let Tree::Definition(definition) = tree else {
        return Err(format!("{place} is no definition"));
    };
    Ok(match definition {
        TreeDefinition::Bound(bound) => Value::Definition(bound.clone()),
        TreeDefinition::Handed(handed) => Value::Handed(handed.clone()),
        TreeDefinition::Methods(methods) => {
            let type_name = type_name.unwrap_or_default();
            let nested = binding.nested(type_name).ok_or_else(|| {
                format!("{place} is a {type_name}, which the contract nests no description of")
            })?;
            Value::Handed(
                served(nested, (**methods).clone()).map_err(|why| format!("{place}: {why}"))?,
            )
        }
    })
}

fn struct_of(
    binding: &Binding,
    tree: &Tree,
    type_name: Option<&str>,
    place: &str,
) -> Result<Value, String> {
    let Tree::Record(entries) = tree else {
        return Err(format!("{place} is no record"));
    };
    let laid_out = binding
        .layouts()
        .laid_out(type_name)
        .ok_or_else(|| format!("{place} is of no struct"))?;
    let mut members = Members::with_capacity(entries.len());
    for (key, tree) in entries {
        let member = laid_out
            .position_of(key)
            .map(|position| &laid_out.described.members[laid_out.visible[position].index])
            .ok_or_else(|| format!("{place} has no member {key} a provider answers"))?;
        let at = format!("{place}.{key}");
        let value = value_of(
            binding,
            tree,
            member.kind,
            member.element,
            member.type_name.as_deref(),
            &at,
        )?;
        if let Some(value) = value {
            members.insert(key.as_str(), value);
        }
    }
    Ok(Value::Struct(members))
}

/// A text equal for two trees exactly when they are equal answers, a definition by its identity.
fn tree_key(tree: &Tree, key: &mut String) {
    match tree {
        Tree::Null => key.push('n'),
        Tree::Boolean(flag) => key.push(if *flag { 'T' } else { 'F' }),
        Tree::Number(number) => key.push_str(&format!("#{:x};", number.to_bits())),
        Tree::Text(text) => key.push_str(&format!("t{}:{text}", text.len())),
        Tree::List(items) => {
            key.push('[');
            items.iter().for_each(|item| tree_key(item, key));
            key.push(']');
        }
        Tree::Record(members) => {
            key.push('{');
            for (name, member) in members {
                key.push_str(&format!("{}:{name}", name.len()));
                tree_key(member, key);
            }
            key.push('}');
        }
        Tree::Definition(definition) => key.push_str(&match definition {
            TreeDefinition::Bound(bound) => format!("B{:x};", bound.address()),
            TreeDefinition::Handed(handed) => format!("H{:x};", handed.address()),
            TreeDefinition::Methods(methods) => format!("M{:x};", Arc::as_ptr(methods) as usize),
        }),
    }
}

/// Whether an answer of `kind` is one word of its own, which nothing outlives.
fn is_word(kind: u32) -> bool {
    matches!(
        kind,
        KIND_U32 | KIND_U64 | KIND_I64 | KIND_F64 | KIND_SIZE | KIND_HANDLE
    )
}

/// The parameters counting another, which a record of inputs or answers leaves out.
fn is_count(parameters: &[Parameter], parameter: &Parameter) -> bool {
    parameters
        .iter()
        .any(|other| other.count.as_deref() == Some(&*parameter.name))
}

impl NativeContract {
    /// Binds the contract `description` describes.
    ///
    /// # Safety
    /// `description` is a `const weivel_standard_description *` the standard's check passed, which outlives the
    /// contract.
    pub(crate) unsafe fn of(description: usize) -> Result<NativeContract, String> {
        // SAFETY: as the caller promised.
        let read = unsafe { super::reader::read(description) }
            .map_err(|unreadable| format!("the contract cannot be read: {unreadable:?}"))?;
        Ok(NativeContract::of_binding(Binding::new(
            read,
            &Mapping::Unowned,
            &Holdings::of_a_library(),
        )?))
    }

    /// The contract `binding` binds.
    pub(super) fn of_binding(binding: Arc<Binding>) -> NativeContract {
        NativeContract {
            binding,
            written: Mutex::new(Written::default()),
        }
    }

    fn operation(&self, index: u32) -> Option<&Operation> {
        self.binding.description().operations.get(index as usize)
    }

    /// What the operation at `index` returns, as its description says.
    pub(super) fn returns(&self, index: u32) -> Option<u32> {
        self.operation(index).map(|operation| operation.returns)
    }

    /// Calls the method of `methods` the operation at `operation` names with the inputs `native` holds, and writes what
    /// it answered where the answers' pointers point: OK with the record of its answers, NONE when it answered nothing
    /// or null, REFUSED with its failure as the refusal's detail, REFUSED for an operation the object does not offer or
    /// an input it cannot read, and OUTCOME_UNKNOWN for an answer it cannot carry, since the method ran, and for a
    /// failure that says so.
    ///
    /// # Safety
    /// `native` is a SERVE record's native arguments for the operation, the engine's until the call is answered.
    pub(crate) unsafe fn serve(
        &self,
        methods: &Methods,
        operation: u32,
        native: *const *mut c_void,
    ) -> ServedCall {
        let Some(operation) = self.operation(operation) else {
            return ServedCall::answered(STATUS_REFUSED);
        };
        let parameters = &operation.parameters[1.min(operation.parameters.len())..];
        // SAFETY: as the caller promised, one pointer per parameter after the context.
        let places: Vec<usize> = (0..parameters.len())
            .map(|at| unsafe { *native.add(at) } as usize)
            .collect();
        // SAFETY: each place holds its parameter's value.
        let inputs = match unsafe { self.inputs_of(parameters, &places) } {
            Ok(inputs) => inputs,
            Err(detail) => return self.refuse(operation, parameters, &places, &detail),
        };
        let answered = methods
            .call(&operation.name, Some(&Tree::Record(inputs)))
            .unwrap_or_else(|| Err(format!("the provider offers no {}", operation.name).into()));
        if matches!(answered, Ok(None) | Ok(Some(Tree::Null)))
            && operation.returns == RETURNS_STATUS
        {
            return ServedCall::answered(STATUS_NONE);
        }
        let answered = match answered {
            Ok(answered) => answered,
            Err(MethodFailure::OutcomeUnknown(why)) => return ServedCall::unknown(why),
            Err(MethodFailure::Refused(why)) => {
                return self.refuse(operation, parameters, &places, &why);
            }
        };
        let written = answers_of(answered).and_then(|answers| {
            // SAFETY: each answer's place is an empty place of its kind.
            unsafe { self.write_answers(operation, parameters, &places, &answers) }
        });
        match written {
            Ok(()) => ServedCall::answered(STATUS_OK),
            Err(why) => ServedCall::unknown(why),
        }
    }

    /// The inputs by name, each read as its parameter describes it.
    ///
    /// # Safety
    /// Each place holds its parameter's value.
    unsafe fn inputs_of(
        &self,
        parameters: &[Parameter],
        places: &[usize],
    ) -> Result<Vec<(String, Tree)>, String> {
        let mut answering = ServedInputs {
            binding: &self.binding,
        };
        let mut reader = Reader {
            layouts: self.binding.layouts(),
            answering: &mut answering,
        };
        let mut inputs = Vec::new();
        for (parameter, place) in parameters.iter().zip(places) {
            if parameter.role != ROLE_INPUT || is_count(parameters, parameter) {
                continue;
            }
            let count = match &parameter.count {
                Some(count) => parameters
                    .iter()
                    .zip(places)
                    .find(|(counting, _)| *counting.name == **count)
                    // SAFETY: a count is a SIZE input, which its place holds.
                    .map_or(0, |(_, place)| unsafe {
                        (*place as *const usize).read_unaligned()
                    }),
                None => 0,
            };
            // SAFETY: as the caller promised.
            let value = unsafe { reader.input(parameter, *place, count) }?;
            inputs.push((
                parameter.name.to_string(),
                value.map_or(Tree::Null, tree_of),
            ));
        }
        Ok(inputs)
    }

    /// How many parameters the operation at `index` takes after its context.
    pub(super) fn parameters_after_context(&self, index: u32) -> usize {
        self.operation(index)
            .map_or(0, |operation| operation.parameters.len().saturating_sub(1))
    }

    /// Ends what a call of this contract answered at `released`: the memory written there, or, for a handle the method
    /// answered, the method of the release's name handed the handle under its parameter's name.
    pub(crate) fn release(&self, methods: &Methods, operation: u32, released: u64) {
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
        let Some(None) = kept else {
            return;
        };
        let Some(release) = self.operation(operation) else {
            return;
        };
        let Some(parameter) = release.parameters.get(1) else {
            return;
        };
        let handed = Tree::Record(vec![(
            parameter.name.to_string(),
            Tree::Number(released as f64),
        )]);
        let _ = methods.call(&release.name, Some(&handed));
    }

    fn refuse(
        &self,
        operation: &Operation,
        parameters: &[Parameter],
        places: &[usize],
        detail: &str,
    ) -> ServedCall {
        let refusal = parameters
            .iter()
            .zip(places)
            .find(|(parameter, _)| parameter.role == ROLE_REFUSAL);
        if let Some((parameter, place)) = refusal {
            // SAFETY: the refusal's value is a pointer to its empty struct.
            let block = unsafe { *(*place as *const usize) };
            if block != 0 {
                let members = vec![(REFUSAL_DETAIL.to_owned(), Tree::Text(detail.to_owned()))];
                // SAFETY: as above.
                let _ = unsafe { self.fill(operation, parameter, &Tree::Record(members), block) };
            }
        }
        ServedCall::answered(STATUS_REFUSED)
    }

    /// # Safety
    /// Each answer's place holds a pointer to an empty place of its kind.
    unsafe fn write_answers(
        &self,
        operation: &Operation,
        parameters: &[Parameter],
        places: &[usize],
        answers: &[(String, Tree)],
    ) -> Result<(), String> {
        let mut counts = Vec::new();
        let mut kept = Vec::new();
        for (parameter, place) in parameters.iter().zip(places) {
            if parameter.role != ROLE_ANSWER || is_count(parameters, parameter) {
                continue;
            }
            let Some(tree) = find(answers, &parameter.name) else {
                continue;
            };
            // SAFETY: as the caller promised.
            let block = unsafe { *(*place as *const usize) };
            if block == 0 {
                continue;
            }
            let is_released_memory = parameter.release.is_some() && !is_word(parameter.kind);
            let count = if is_released_memory {
                let mut arena = Arena::default();
                // SAFETY: as the caller promised.
                let count =
                    unsafe { self.write_answer(operation, parameter, tree, block, &mut arena) }?;
                kept.push((block, Some(arena)));
                count
            } else {
                // SAFETY: as the caller promised.
                unsafe { self.fill(operation, parameter, tree, block) }?
            };
            if let Some(counted) = &parameter.count {
                counts.push((counted.clone(), count));
            }
            if parameter.kind == KIND_HANDLE && parameter.release.is_some() {
                kept.push((number(tree, &parameter.name)? as usize, None));
            }
        }
        for (counted, count) in counts {
            let place = parameters
                .iter()
                .zip(places)
                .find(|(parameter, _)| *parameter.name == *counted);
            if let Some((_, place)) = place {
                // SAFETY: a count answer's place points at its empty `size_t`.
                let block = unsafe { *(*place as *const usize) };
                if block != 0 {
                    // SAFETY: as above.
                    unsafe { (block as *mut usize).write_unaligned(count) };
                }
            }
        }
        for (place, arena) in kept {
            self.keep_place(place, arena);
        }
        Ok(())
    }

    /// Fills `block` with an answer its release never ends: a scalar or a handle as itself, anything else from the one
    /// copy of an equal answer this contract keeps, written the first time it is answered. Answers its count.
    ///
    /// # Safety
    /// `block` is an empty answer of the parameter's kind.
    unsafe fn fill(
        &self,
        operation: &Operation,
        parameter: &Parameter,
        tree: &Tree,
        block: usize,
    ) -> Result<usize, String> {
        if is_word(parameter.kind) {
            // SAFETY: as the caller promised.
            return unsafe {
                self.write_answer(operation, parameter, tree, block, &mut Arena::default())
            };
        }
        let mut answer = String::new();
        tree_key(tree, &mut answer);
        let key = (
            operation.name.to_string(),
            parameter.name.to_string(),
            answer,
        );
        let size = self.filled_size(parameter);
        let mut written = self
            .written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(kept) = written.unreleased.get(&key) {
            // SAFETY: the block holds an answer of the parameter's kind, `size` bytes, as the kept copy does.
            unsafe { std::ptr::copy_nonoverlapping(kept.filled.as_ptr(), block as *mut u8, size) };
            return Ok(kept.count);
        }
        let mut arena = Arena::default();
        // SAFETY: as the caller promised.
        let count = unsafe { self.write_answer(operation, parameter, tree, block, &mut arena) }?;
        // SAFETY: as above; the answer was just written there.
        let filled = unsafe { std::slice::from_raw_parts(block as *const u8, size) }.to_vec();
        written.unreleased.insert(
            key,
            Unreleased {
                filled,
                count,
                _arena: arena,
                _answered: tree.clone(),
            },
        );
        Ok(count)
    }

    /// How many bytes an answer of `parameter` fills its place with: a struct's, a value tree's, or one word.
    fn filled_size(&self, parameter: &Parameter) -> usize {
        match parameter.kind {
            KIND_VALUE => size_of::<ValueTree>(),
            KIND_POINTER | KIND_STRUCT
                if parameter.element == KIND_STRUCT || parameter.kind == KIND_STRUCT =>
            {
                self.binding
                    .layouts()
                    .laid_out(parameter.type_name.as_deref())
                    .map_or(size_of::<usize>(), |laid_out| laid_out.described.size)
            }
            _ => size_of::<usize>(),
        }
    }

    /// # Safety
    /// `block` is an empty answer of the parameter's kind.
    unsafe fn write_answer(
        &self,
        operation: &Operation,
        parameter: &Parameter,
        tree: &Tree,
        block: usize,
        arena: &mut Arena,
    ) -> Result<usize, String> {
        let layouts = self.binding.layouts();
        let place = format!("the answer {}", parameter.name);
        let Some(value) = value_of(
            &self.binding,
            tree,
            parameter.kind,
            parameter.element,
            parameter.type_name.as_deref(),
            &place,
        )?
        else {
            return Ok(0);
        };
        let mut writer = Writer::answering(layouts, std::mem::take(arena));
        // SAFETY: as the caller promised.
        let count = unsafe { writer.answer(&operation.name, parameter, &value, block) };
        *arena = writer.arena;
        count
    }

    fn keep_place(&self, place: usize, arena: Option<Arena>) {
        self.written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .by_place
            .entry(place)
            .or_default()
            .push_back(arena);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{c_char, c_void};

    use super::{NativeContract, ServedCall};
    use crate::core::{STATUS_OK, STATUS_OUTCOME_UNKNOWN, STATUS_REFUSED};
    use crate::host::description::abi::{
        KIND_CONTEXT, KIND_F64, KIND_I64, KIND_SIZE, KIND_TEXT, KIND_U32, KIND_U64, RETURNS_STATUS,
        ROLE_ANSWER, ROLE_INPUT,
    };
    use crate::host::description::definition::Binding;
    use crate::host::description::described::{Description, Operation, Parameter};
    use crate::host::description::holdings::{Holdings, Mapping};
    use crate::host::description::value::{CallStatus, DescribedCallError, Tree};
    use crate::host::{MethodFailure, MethodResult, Methods};

    fn parameter(name: &str, kind: u32, role: u32) -> Parameter {
        Parameter {
            name: name.into(),
            kind,
            role,
            element: 0,
            type_name: None,
            count: None,
            release: None,
        }
    }

    /// A contract of one `find(context, key, found)` answering a text no release ends.
    fn finder() -> NativeContract {
        let description = Description {
            revision: 0,
            address: 0,
            definition: "finder".to_owned(),
            types: Vec::new(),
            enums: Vec::new(),
            operations: vec![Operation {
                name: "find".to_owned(),
                offset: 0,
                returns: RETURNS_STATUS,
                parameters: vec![
                    parameter("context", KIND_CONTEXT, ROLE_INPUT),
                    parameter("key", KIND_TEXT, ROLE_INPUT),
                    parameter("found", KIND_TEXT, ROLE_ANSWER),
                ],
            }],
            blocking: Vec::new(),
            cancelled: Vec::new(),
            cancelling: Vec::new(),
            definitions: Vec::new(),
        };
        NativeContract::of_binding(
            Binding::new(description, &Mapping::Unowned, &Holdings::of_a_library())
                .expect("the finder binds"),
        )
    }

    /// Serves one `find` of `key`, answering where the text it found lies.
    fn found(contract: &NativeContract, methods: &Methods) -> usize {
        let key = c"key".as_ptr();
        let mut text: *const c_char = std::ptr::null();
        let found: *mut *const c_char = &mut text;
        let native = [
            (&raw const key).cast_mut().cast::<c_void>(),
            (&raw const found).cast_mut().cast::<c_void>(),
        ];
        // SAFETY: one pointer per parameter after the context, each at its value, as a SERVE record's.
        let served = unsafe { contract.serve(methods, 0, native.as_ptr()) };
        assert_eq!(served, ServedCall::answered(STATUS_OK));
        text as usize
    }

    #[test]
    fn an_equal_answer_no_release_ends_is_kept_once_and_answered_as_the_same_memory() {
        let contract = finder();
        let methods = Methods::new().with("find", |_| {
            Ok(Some(Tree::Record(vec![(
                "found".to_owned(),
                Tree::Text("kept".to_owned()),
            )])))
        });
        let first = found(&contract, &methods);
        let second = found(&contract, &methods);
        assert_ne!(first, 0);
        assert_eq!(first, second);
        let written = contract.written.lock().expect("unpoisoned");
        assert_eq!(written.unreleased.len(), 1);
    }

    /// What one `find` is told whose method ends as `ended`.
    fn told(ended: fn() -> MethodResult) -> ServedCall {
        let key = c"key".as_ptr();
        let mut text: *const c_char = std::ptr::null();
        let found: *mut *const c_char = &mut text;
        let native = [
            (&raw const key).cast_mut().cast::<c_void>(),
            (&raw const found).cast_mut().cast::<c_void>(),
        ];
        let methods = Methods::new().with("find", move |_| ended());
        // SAFETY: one pointer per parameter after the context, each at its value, as a SERVE record's.
        unsafe { finder().serve(&methods, 0, native.as_ptr()) }
    }

    #[test]
    fn an_answer_that_cannot_be_handed_over_is_an_unknown_outcome_and_a_failure_a_refusal() {
        let unwritable: fn() -> MethodResult = || {
            Ok(Some(Tree::Record(vec![(
                "found".to_owned(),
                Tree::Number(1.0),
            )])))
        };
        let no_record: fn() -> MethodResult = || Ok(Some(Tree::Text("found".to_owned())));
        for ended in [unwritable, no_record] {
            let served = told(ended);
            assert_eq!(served.status, STATUS_OUTCOME_UNKNOWN);
            assert!(served.unknown.is_some());
        }
        assert_eq!(
            told(|| Err("nothing done".into())),
            ServedCall::answered(STATUS_REFUSED)
        );
    }

    /// What a call of another program's `find` ended with, as a method that made it is told.
    fn nested(status: CallStatus) -> DescribedCallError {
        DescribedCallError {
            operation: "find".to_owned(),
            status,
            detail: None,
            fix: None,
        }
    }

    #[test]
    fn a_method_that_panicked_may_have_done_its_work() {
        let served = told(|| panic!("half way"));
        assert_eq!(served.status, STATUS_OUTCOME_UNKNOWN);
        assert!(served.unknown.is_some_and(|why| why.contains("half way")));
    }

    #[test]
    fn a_method_passes_on_what_the_call_it_made_was_told() {
        let served = told(|| Err(nested(CallStatus::Returned(STATUS_OUTCOME_UNKNOWN)).into()));
        assert_eq!(served.status, STATUS_OUTCOME_UNKNOWN);
        assert!(served.unknown.is_some_and(|why| why.contains("find")));
        assert_eq!(
            told(|| Err(nested(CallStatus::ProviderFault).into())).status,
            STATUS_OUTCOME_UNKNOWN
        );
        for beyond in [STATUS_OUTCOME_UNKNOWN + 1, 77, -1] {
            let failed = nested(CallStatus::Returned(beyond));
            assert!(failed.is_outcome_unknown());
            assert!(matches!(failed.into(), MethodFailure::OutcomeUnknown(_)));
        }
        for nothing_done in [
            || Err(nested(CallStatus::Returned(STATUS_REFUSED)).into()),
            || Err(nested(CallStatus::CallersMistake).into()),
            || Err(nested(CallStatus::Unloaded).into()),
        ] {
            assert_eq!(told(nothing_done), ServedCall::answered(STATUS_REFUSED));
        }
    }

    /// The wire probe's `scalars`, as its description lays it out: eleven parameters, the context included.
    fn scalars_contract() -> NativeContract {
        let scalars: Vec<Parameter> = [
            ("context", KIND_CONTEXT, ROLE_INPUT),
            ("flags", KIND_U32, ROLE_INPUT),
            ("big", KIND_U64, ROLE_INPUT),
            ("delta", KIND_I64, ROLE_INPUT),
            ("ratio", KIND_F64, ROLE_INPUT),
            ("amount", KIND_SIZE, ROLE_INPUT),
            ("inverted", KIND_U32, ROLE_ANSWER),
            ("doubled", KIND_U64, ROLE_ANSWER),
            ("negated", KIND_I64, ROLE_ANSWER),
            ("half", KIND_F64, ROLE_ANSWER),
            ("grown", KIND_SIZE, ROLE_ANSWER),
        ]
        .into_iter()
        .map(|(name, kind, role)| parameter(name, kind, role))
        .collect();
        let description = Description {
            revision: 0,
            address: 0,
            definition: "probe".to_owned(),
            types: Vec::new(),
            enums: Vec::new(),
            operations: vec![Operation {
                name: "scalars".to_owned(),
                offset: 0,
                returns: RETURNS_STATUS,
                parameters: scalars,
            }],
            blocking: Vec::new(),
            cancelled: Vec::new(),
            cancelling: Vec::new(),
            definitions: Vec::new(),
        };
        NativeContract::of_binding(
            Binding::new(description, &Mapping::Unowned, &Holdings::of_a_library())
                .expect("an operation of eleven parameters binds"),
        )
    }

    fn number(arguments: Option<&Tree>, name: &str) -> f64 {
        let Some(Tree::Record(members)) = arguments else {
            return f64::NAN;
        };
        match members.iter().find(|(member, _)| member == name) {
            Some((_, Tree::Number(number))) => *number,
            _ => f64::NAN,
        }
    }

    #[test]
    fn an_operation_of_eleven_parameters_is_served_each_input_and_answers_each() {
        let contract = scalars_contract();
        let methods = Methods::new().with("scalars", |arguments| {
            let answered = [
                ("inverted", f64::from(!(number(arguments, "flags") as u32))),
                ("doubled", number(arguments, "big") * 2.0),
                ("negated", -number(arguments, "delta")),
                ("half", number(arguments, "ratio") / 2.0),
                ("grown", number(arguments, "amount") + 1.0),
            ];
            Ok(Some(Tree::Record(
                answered
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), Tree::Number(value)))
                    .collect(),
            )))
        });
        let (flags, big, delta, ratio, amount) =
            (0x0F0F_0F0F_u32, 1024_u64, -12_i64, 5.5_f64, 41_usize);
        let (mut inverted, mut doubled, mut negated, mut half, mut grown) =
            (0_u32, 0_u64, 0_i64, 0_f64, 0_usize);
        let answers = [
            (&raw mut inverted).cast::<c_void>(),
            (&raw mut doubled).cast::<c_void>(),
            (&raw mut negated).cast::<c_void>(),
            (&raw mut half).cast::<c_void>(),
            (&raw mut grown).cast::<c_void>(),
        ];
        let native = [
            (&raw const flags).cast_mut().cast::<c_void>(),
            (&raw const big).cast_mut().cast::<c_void>(),
            (&raw const delta).cast_mut().cast::<c_void>(),
            (&raw const ratio).cast_mut().cast::<c_void>(),
            (&raw const amount).cast_mut().cast::<c_void>(),
            (&raw const answers[0]).cast_mut().cast::<c_void>(),
            (&raw const answers[1]).cast_mut().cast::<c_void>(),
            (&raw const answers[2]).cast_mut().cast::<c_void>(),
            (&raw const answers[3]).cast_mut().cast::<c_void>(),
            (&raw const answers[4]).cast_mut().cast::<c_void>(),
        ];
        // SAFETY: one pointer per parameter after the context, each at its value, as a SERVE record's.
        let served = unsafe { contract.serve(&methods, 0, native.as_ptr()) };
        assert_eq!(served, ServedCall::answered(STATUS_OK));
        assert_eq!(
            (inverted, doubled, negated, half, grown),
            (0xF0F0_F0F0, 2048, 12, 2.75, 42)
        );
    }
}
