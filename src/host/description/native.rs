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
    ROLE_ANSWER, ROLE_INPUT, ROLE_REFUSAL,
};
use super::definition::{Binding, Environment};
use super::described::{Operation, Parameter};
use super::holdings::{Holdings, Mapping};
use super::memory::Arena;
use super::read::{Answering, Reader};
use super::served::served;
use super::value::{Members, Tree, TreeDefinition, Value};
use super::write::Writer;
use crate::host::Methods;

/// A refusal's member a refused method's text is written to.
const REFUSAL_DETAIL: &str = "detail";
const STATUS_OK: u32 = 0;
const STATUS_NONE: u32 = 1;
const STATUS_REFUSED: u32 = 3;

/// What was written into answered memory: the arena each place's answer lies in, kept until the RELEASE record naming
/// the place, and each handle answered with a release, under the handle, with no arena; each place's oldest first,
/// since the engine may hand the same place again once it freed the first. An answer whose operation names no release
/// for it is the provider's (`docs/descriptions.md`, "How long an answer lives"), so its arena is kept as long as the
/// contract is.
#[derive(Default)]
struct Written {
    by_place: BTreeMap<usize, VecDeque<Option<Arena>>>,
    unreleased: Vec<Arena>,
}

/// A contract's description, bound to serve a `Methods` object's calls in C memory.
pub(crate) struct NativeContract {
    binding: Arc<Binding>,
    written: Mutex<Written>,
}

/// What became of one served call: the `weivel_status` to answer it with.
pub(crate) type ServedStatus = u32;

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
        Ok(NativeContract::of_binding(Binding::new(read)?))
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
    /// or null, REFUSED with its failure as the refusal's detail, and REFUSED for an operation the object does not
    /// offer or a value it cannot carry.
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
            .unwrap_or_else(|| Err(format!("the provider offers no {}", operation.name)));
        if matches!(answered, Ok(None) | Ok(Some(Tree::Null)))
            && operation.returns == RETURNS_STATUS
        {
            return STATUS_NONE;
        }
        match answered.and_then(answers_of) {
            // SAFETY: each answer's place is an empty place of its kind.
            Ok(answers) => {
                match unsafe { self.write_answers(operation, parameters, &places, &answers) } {
                    Ok(()) => STATUS_OK,
                    Err(detail) => self.refuse(operation, parameters, &places, &detail),
                }
            }
            Err(detail) => self.refuse(operation, parameters, &places, &detail),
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

    /// Ends what a call of this contract answered at `released`: the memory written there, or, for a handle the method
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
        if kept.is_some() {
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
        operation: &Operation,
        parameters: &[Parameter],
        places: &[usize],
        detail: &str,
    ) -> ServedStatus {
        let refusal = parameters
            .iter()
            .zip(places)
            .find(|(parameter, _)| parameter.role == ROLE_REFUSAL);
        if let Some((parameter, place)) = refusal {
            // SAFETY: the refusal's value is a pointer to its empty struct.
            let block = unsafe { *(*place as *const usize) };
            if block != 0 {
                let members = vec![(REFUSAL_DETAIL.to_owned(), Tree::Text(detail.to_owned()))];
                let mut arena = Arena::default();
                // SAFETY: as above.
                let written = unsafe {
                    self.write_answer(
                        operation,
                        parameter,
                        &Tree::Record(members),
                        block,
                        &mut arena,
                    )
                };
                if written.is_ok() {
                    self.keep(parameter, block, arena);
                }
            }
        }
        STATUS_REFUSED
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
            let mut arena = Arena::default();
            // SAFETY: as the caller promised.
            let count =
                unsafe { self.write_answer(operation, parameter, tree, block, &mut arena) }?;
            if let Some(counted) = &parameter.count {
                counts.push((counted.clone(), count));
            }
            if parameter.kind == KIND_HANDLE {
                if parameter.release.is_some() {
                    kept.push((parameter, number(tree, &parameter.name)? as usize, None));
                }
            } else if !matches!(
                parameter.kind,
                KIND_U32 | KIND_U64 | KIND_I64 | KIND_F64 | KIND_SIZE
            ) {
                kept.push((parameter, block, Some(arena)));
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
        for (parameter, place, arena) in kept {
            match arena {
                Some(arena) => self.keep(parameter, place, arena),
                None => self.keep_place(place, None),
            }
        }
        Ok(())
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

    fn keep(&self, parameter: &Parameter, place: usize, arena: Arena) {
        if parameter.release.is_some() {
            self.keep_place(place, Some(arena));
        } else {
            self.written
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .unreleased
                .push(arena);
        }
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
