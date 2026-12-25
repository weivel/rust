//! One operation of a described definition: its parameter steps and its answer and refusal blocks planned once at
//! the bind, and each call made from them.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Arc;

use super::abi::{
    KIND_CONTEXT, KIND_HANDLE, KIND_POINTER, KIND_VALUE, ROLE_ANSWER, ROLE_INPUT, ROLE_REFUSAL,
    ValueTree,
};
use super::beside::UnboundDefinition;
use super::calls::{DescriptionCalls, PreparedCalls};
use super::definition::{BoundDefinition, Environment};
use super::described::{Operation, Parameter};
use super::holdings::{CarriedScope, DescribedHandle, Holdings, KeptAnswer, KeptBlocks, Mapping};
use super::invoke::{ReleaseCall, Slot};
use super::layouts::{LayoutRefusal, Layouts};
use super::memory::{Arena, get, put, put_slot};
use super::read::{Answering, Reader};
use super::value::{
    Answers, CallStatus, DescribedAnswer, DescribedCallError, Inputs, Members, Value,
};
use super::write::Writer;
use crate::core::{STATUS_NONE, STATUS_OK, STATUS_REFUSED};

/// How large a block an answer or a refusal is handed, and the size its leading `size` is set to, if it has one.
#[derive(Debug, Clone, Copy)]
struct BlockShape {
    bytes: usize,
    leading_size: Option<u32>,
}

/// What one parameter is handed, worked out at the bind.
#[derive(Debug, Clone, Copy)]
enum Step {
    Answer(usize),
    Refusal,
    Count,
    Input { count: Option<usize> },
}

/// One operation, planned once at the bind and shared by every definition its description binds.
#[derive(Debug)]
pub(crate) struct OperationPlan {
    pub(crate) name: String,
    pub(crate) offset: usize,
    /// Its index among the description's operations, releases included, which the standard calls it by.
    index: usize,
    parameters: Vec<Parameter>,
    /// One step per parameter after the context.
    steps: Vec<Step>,
    input_names: Vec<Arc<str>>,
    answers: Vec<(usize, BlockShape)>,
    /// The answers' names, in their order, which every call's answers share.
    answer_names: Arc<[Arc<str>]>,
    refusal: Option<(usize, BlockShape)>,
}

/// What a call reaches beyond its plan: the definition, its description's calls and the operation's function, its
/// releases, its binary and its holdings, and how a definition its answer carries is bound.
pub(crate) struct CallTarget<'a> {
    pub(crate) layouts: &'a Layouts,
    pub(crate) calls: &'a DescriptionCalls,
    pub(crate) definition: usize,
    pub(crate) function: usize,
    pub(crate) releases: &'a BTreeMap<String, ReleaseCall>,
    pub(crate) mapping: &'a Mapping,
    pub(crate) holdings: &'a Arc<Holdings>,
    pub(crate) carrier: &'a dyn CarriedBinder,
}

/// Binds a definition an answer carries, from the description nested for it.
pub(crate) trait CarriedBinder {
    fn bind_carried(
        &self,
        type_name: &str,
        pointer: usize,
    ) -> Result<(BoundDefinition, Arc<CarriedScope>), String>;
}

fn shape_of(layouts: &Layouts, parameter: &Parameter) -> BlockShape {
    let laid_out = layouts.laid_out(parameter.type_name.as_deref());
    match (parameter.kind, laid_out) {
        (KIND_POINTER, Some(laid_out)) => BlockShape {
            bytes: laid_out.described.size,
            leading_size: laid_out.leading_size,
        },
        (KIND_VALUE, _) => BlockShape {
            bytes: size_of::<ValueTree>(),
            leading_size: Some(size_of::<ValueTree>() as u32),
        },
        _ => BlockShape {
            bytes: size_of::<u64>(),
            leading_size: None,
        },
    }
}

impl OperationPlan {
    /// Plans `operation`, the description's operation at `index`, refusing one this binding cannot call.
    pub(crate) fn new(
        operation: &Operation,
        index: usize,
        layouts: &Layouts,
    ) -> Result<OperationPlan, LayoutRefusal> {
        let parameters = &operation.parameters;
        if parameters
            .first()
            .is_none_or(|first| first.kind != KIND_CONTEXT)
        {
            return Err(format!(
                "its operation {} takes no context first",
                operation.name
            ));
        }
        let counted: Vec<&str> = parameters
            .iter()
            .filter_map(|parameter| parameter.count.as_deref())
            .collect();
        let index_of = |name: &str| {
            parameters
                .iter()
                .position(|parameter| &*parameter.name == name)
        };
        let mut plan = OperationPlan {
            name: operation.name.clone(),
            offset: operation.offset,
            index,
            parameters: parameters.clone(),
            steps: Vec::new(),
            input_names: Vec::new(),
            answers: Vec::new(),
            answer_names: Arc::new([]),
            refusal: None,
        };
        for (index, parameter) in parameters.iter().enumerate().skip(1) {
            let step = match parameter.role {
                ROLE_ANSWER => {
                    plan.answers.push((index, shape_of(layouts, parameter)));
                    Step::Answer(plan.answers.len() - 1)
                }
                ROLE_REFUSAL => {
                    plan.refusal = Some((index, shape_of(layouts, parameter)));
                    Step::Refusal
                }
                ROLE_INPUT if counted.contains(&&*parameter.name) => Step::Count,
                _ => {
                    plan.input_names.push(parameter.name.clone());
                    Step::Input {
                        count: parameter
                            .count
                            .as_deref()
                            .and_then(index_of)
                            .map(|count| count - 1),
                    }
                }
            };
            plan.steps.push(step);
        }
        plan.answer_names = plan
            .answers
            .iter()
            .map(|(index, _)| parameters[*index].name.clone())
            .collect();
        Ok(plan)
    }

    /// The names of its answer parameters, in the order it takes them.
    pub(crate) fn answer_names(&self) -> Vec<&str> {
        self.answers
            .iter()
            .map(|(index, _)| &*self.parameters[*index].name)
            .collect()
    }

    /// The parameters a caller writes, by name.
    pub(crate) fn input(&self, name: &str) -> Option<&Parameter> {
        self.input_names
            .iter()
            .any(|input| &**input == name)
            .then(|| {
                self.parameters
                    .iter()
                    .find(|parameter| &*parameter.name == name)
            })
            .flatten()
    }

    fn mistake(&self, detail: String) -> DescribedCallError {
        DescribedCallError::mistake(&self.name, detail)
    }

    /// Calls the operation with `inputs` through `target`: every input written into memory of the call's own, the
    /// one native call made, every answer copied out and released, but one carrying a definition, which lives until
    /// its own release.
    pub(crate) fn call(
        &self,
        target: &CallTarget<'_>,
        inputs: &Inputs,
    ) -> Result<DescribedAnswer, DescribedCallError> {
        if target.function == 0 {
            return Err(self.mistake(format!(
                "its provider does not offer {}: the struct its library answered ends before it, or holds NULL there",
                self.name
            )));
        }
        if let Some(unknown) = inputs
            .keys()
            .find(|name| !self.input_names.iter().any(|input| **input == ***name))
        {
            return Err(self.mistake(format!(
                "{} has no input {unknown} a caller writes; it takes {}",
                self.name,
                self.input_names.join(", ")
            )));
        }
        let mut arena = Arena::take();
        let blocks = self.blocks(&mut arena);
        let mut writer = Writer::new(target.layouts, target.holdings.library(), arena);
        let mut arguments = match self.arguments(&mut writer, &blocks, inputs) {
            Ok(arguments) => arguments,
            Err(detail) => {
                writer.arena.give_back();
                return Err(self.mistake(detail));
            }
        };
        let arena = writer.arena;
        let Some(mapped) = target.mapping.hold() else {
            arena.give_back();
            if target.mapping.carrier_ended() {
                return Err(self.mistake(
                    "the definition was carried by an answer that has ended, and lives only as long as that answer"
                        .to_owned(),
                ));
            }
            return Err(DescribedCallError {
                operation: self.name.clone(),
                status: CallStatus::Unloaded,
                detail: Some("the library's binary has closed".to_owned()),
                fix: None,
            });
        };
        let invoked = target
            .calls
            .with_prepared(|calls| self.invoke(calls, target.definition, &mut arguments))
            .unwrap_or_else(|detail| Err(self.mistake(detail)));
        let outcome = match invoked {
            Ok(status) => self.outcome(target, status, blocks, arena),
            Err(failure) => self.finish(target, &blocks, arena, Err(failure)),
        };
        drop(mapped);
        outcome
    }

    /// Makes the one native call, answering the status the operation returned, or the standard's when it made none.
    fn invoke(
        &self,
        calls: &PreparedCalls,
        definition: usize,
        arguments: &mut Arguments,
    ) -> Result<i32, DescribedCallError> {
        // SAFETY: the definition is laid out by the description the calls were prepared from, its binary held mapped
        // across the call; each argument points at a cell of its parameter's kind, and every pointer among them lies
        // in the call's arena or its blocks, which live past the call.
        unsafe { calls.invoke(definition, self.index, arguments.as_mut_slice()) }.map_err(
            |status| {
                self.mistake(format!(
                    "the standard made no call of {}: status {status}",
                    self.name
                ))
            },
        )
    }

    /// The answer blocks and the refusal block, cut from the call's arena, each empty with its leading size set.
    fn blocks(&self, arena: &mut Arena) -> CallBlocks {
        let mut block = |shape: &BlockShape| {
            let address = arena.block(shape.bytes);
            if let Some(size) = shape.leading_size {
                // SAFETY: every block is at least one word, and the arena zeroed it.
                unsafe { put(address, size) };
            }
            address
        };
        let answers = block(&BlockShape {
            bytes: self.answers.len().max(1) * size_of::<usize>(),
            leading_size: None,
        });
        for (answer, (_, shape)) in self.answers.iter().enumerate() {
            let address = block(shape);
            // SAFETY: the table holds one address per answer.
            unsafe { put(answers + answer * size_of::<usize>(), address) };
        }
        CallBlocks {
            answers,
            refusal: self.refusal.as_ref().map(|(_, shape)| block(shape)),
        }
    }

    /// The call's arguments as the standard takes them: one pointer per parameter after the context, each at a cell
    /// of the call's arena holding that parameter's value, an answer's and the refusal's the address of its block.
    fn arguments<'a>(
        &'a self,
        writer: &mut Writer<'a>,
        blocks: &CallBlocks,
        inputs: &'a Inputs,
    ) -> Result<Arguments, String> {
        let count = self.steps.len();
        let cells = writer.arena.block(count.max(1) * size_of::<u64>());
        let cell = |position: usize| cells + position * size_of::<u64>();
        for (position, step) in self.steps.iter().enumerate() {
            let parameter = &self.parameters[position + 1];
            match step {
                // SAFETY: every cell is a word of the call's arena.
                Step::Answer(answer) => unsafe { put(cell(position), blocks.answer(*answer)) },
                // SAFETY: as above.
                Step::Refusal => unsafe { put(cell(position), blocks.refusal.unwrap_or(0)) },
                Step::Count => {}
                Step::Input { count } => {
                    let (slot, counted) =
                        writer.input(&self.name, parameter, inputs.get(&*parameter.name))?;
                    // SAFETY: as above; the slot follows the parameter's kind.
                    unsafe { put_slot(cell(position), parameter.kind, slot) }?;
                    if let Some(count) = count {
                        let counter = &self.parameters[count + 1];
                        // SAFETY: as above.
                        unsafe {
                            put_slot(cell(*count), counter.kind, Slot::Word(counted as u64))
                        }?;
                    }
                }
            }
        }
        let pointers = writer.arena.block(count.max(1) * size_of::<*mut c_void>());
        for position in 0..count {
            // SAFETY: the block holds one pointer per parameter after the context.
            unsafe {
                put(
                    pointers + position * size_of::<*mut c_void>(),
                    cell(position),
                )
            };
        }
        Ok(Arguments { pointers, count })
    }

    fn outcome(
        &self,
        target: &CallTarget<'_>,
        status: i32,
        blocks: CallBlocks,
        arena: Arena,
    ) -> Result<DescribedAnswer, DescribedCallError> {
        match status {
            STATUS_OK => {}
            STATUS_NONE => {
                return self.finish(target, &blocks, arena, Ok(DescribedAnswer::None));
            }
            _ => {
                let failure = self.failure(target, status, &blocks);
                return self.finish(target, &blocks, arena, Err(failure));
            }
        }
        let mut carried = Carried {
            target,
            handles: Vec::new(),
            definitions: Vec::new(),
            unbound: Vec::new(),
        };
        let values = match self.read_answers(target, &blocks, &mut carried) {
            Ok(values) => values,
            Err(fault) => {
                carried.release_all();
                return self.finish(
                    target,
                    &blocks,
                    arena,
                    Err(DescribedCallError::fault(&self.name, fault)),
                );
            }
        };
        let only = match self.answers.as_slice() {
            [(index, _)] => Some(self.parameters[*index].name.clone()),
            _ => None,
        };
        if carried.carries_nothing() {
            let answers = Answers {
                values,
                only,
                kept: None,
            };
            return self.finish(
                target,
                &blocks,
                arena,
                Ok(DescribedAnswer::Answered(answers)),
            );
        }
        self.release_refusal(target, &blocks);
        let mut releases = Vec::new();
        self.each_answer_release(target, &blocks, |pointer, release| {
            releases.push((pointer, release))
        });
        let mut arena = arena;
        arena.handles.clear();
        let kept = KeptBlocks {
            releases,
            arena,
            mapping: target.mapping.clone(),
        };
        let kept = Some(carried.keep(kept));
        Ok(DescribedAnswer::Answered(Answers { values, only, kept }))
    }

    /// Releases the refusal and every answer through the releases their description names, gives the arena back,
    /// then answers `answer`.
    fn finish(
        &self,
        target: &CallTarget<'_>,
        blocks: &CallBlocks,
        arena: Arena,
        answer: Result<DescribedAnswer, DescribedCallError>,
    ) -> Result<DescribedAnswer, DescribedCallError> {
        self.release_refusal(target, blocks);
        self.each_answer_release(target, blocks, |pointer, release| release.free(pointer));
        arena.give_back();
        answer
    }

    fn read_answers(
        &self,
        target: &CallTarget<'_>,
        blocks: &CallBlocks,
        carried: &mut Carried<'_>,
    ) -> Result<Members, String> {
        let mut values = Members::named_from(self.answer_names.clone(), self.answers.len());
        let mut reader = Reader {
            layouts: target.layouts,
            answering: carried,
        };
        for (answer, (index, _)) in self.answers.iter().enumerate() {
            let parameter = &self.parameters[*index];
            if let Some(value) = reader.answer(parameter, blocks.answer(answer))? {
                values.push_named(answer as u32, value);
            }
        }
        Ok(values)
    }

    /// Hands `each` every answer block a release frees and that release, in the order the operation takes them.
    fn each_answer_release(
        &self,
        target: &CallTarget<'_>,
        blocks: &CallBlocks,
        mut each: impl FnMut(usize, ReleaseCall),
    ) {
        for (answer, (index, _)) in self.answers.iter().enumerate() {
            let parameter = &self.parameters[*index];
            if parameter.kind == KIND_HANDLE {
                continue;
            }
            let release = parameter
                .release
                .as_deref()
                .and_then(|name| target.releases.get(name));
            if let Some(release) = release {
                each(blocks.answer(answer), *release);
            }
        }
    }

    fn release_refusal(&self, target: &CallTarget<'_>, blocks: &CallBlocks) {
        let Some((index, _)) = &self.refusal else {
            return;
        };
        let release = self.parameters[*index]
            .release
            .as_deref()
            .and_then(|name| target.releases.get(name));
        if let (Some(release), Some(block)) = (release, blocks.refusal) {
            release.free(block);
        }
    }

    fn failure(
        &self,
        target: &CallTarget<'_>,
        status: i32,
        blocks: &CallBlocks,
    ) -> DescribedCallError {
        let refused = self
            .refusal
            .as_ref()
            .zip(blocks.refusal)
            .filter(|_| status == STATUS_REFUSED);
        let texts = refused
            .and_then(|((index, _), block)| {
                let laid_out = target
                    .layouts
                    .laid_out(self.parameters[*index].type_name.as_deref())?;
                Some(Reader::refusal_texts(laid_out, block))
            })
            .unwrap_or(Ok((None, None)));
        let (detail, fix) = match texts {
            Ok(texts) => texts,
            Err(fault) => return DescribedCallError::fault(&self.name, fault),
        };
        DescribedCallError {
            operation: self.name.clone(),
            status: CallStatus::Returned(status),
            detail,
            fix,
        }
    }
}

/// One call's arguments: `count` pointers at `pointers`, a block of the call's arena, each at a cell of that arena.
struct Arguments {
    pointers: usize,
    count: usize,
}

impl Arguments {
    fn as_mut_slice(&mut self) -> &mut [*mut c_void] {
        // SAFETY: the call's arena keeps the block at its address until the call's end, and holds `count` pointers.
        unsafe { std::slice::from_raw_parts_mut(self.pointers as *mut *mut c_void, self.count) }
    }
}

/// The answer blocks and the refusal block one call hands its provider, each in the call's arena, the answers' addresses
/// in a table of that arena, so a call allocates nothing for them.
struct CallBlocks {
    answers: usize,
    refusal: Option<usize>,
}

impl CallBlocks {
    /// The block of the answer at `index` in the plan's answers.
    fn answer(&self, index: usize) -> usize {
        // SAFETY: the table holds one address per answer of the plan, and lives as long as the call's arena.
        unsafe { get(self.answers + index * size_of::<usize>()) }
    }
}

/// What one answer carries beyond its copy: every handle wrapped and every definition bound while it was read.
struct Carried<'a> {
    target: &'a CallTarget<'a>,
    handles: Vec<DescribedHandle>,
    definitions: Vec<(BoundDefinition, Arc<CarriedScope>)>,
    unbound: Vec<(UnboundDefinition, Arc<CarriedScope>)>,
}

impl Answering for Carried<'_> {
    fn handle(&mut self, pointer: usize, type_name: &str, release: Option<&str>) -> Value {
        let release = release
            .and_then(|name| self.target.releases.get(name))
            .copied()
            .unwrap_or(ReleaseCall::new(0, 0));
        let handle = DescribedHandle::hold(
            self.target.holdings,
            pointer,
            type_name,
            release,
            self.target.mapping.clone(),
        );
        self.handles.push(handle.clone());
        Value::Handle(handle)
    }

    fn definition(&mut self, pointer: usize, type_name: &str) -> Result<Value, String> {
        let (definition, scope) = self.target.carrier.bind_carried(type_name, pointer)?;
        self.definitions.push((definition.clone(), scope));
        Ok(Value::Definition(definition))
    }

    fn described_beside(&mut self, definition: usize, description: usize) -> Value {
        let scope = CarriedScope::within(self.target.holdings);
        let environment = Environment {
            mapping: self.target.mapping.clone(),
            holdings: scope.holdings.clone(),
            scope: Some(scope.clone()),
        };
        let unbound = UnboundDefinition::carried(definition, description, environment);
        self.unbound.push((unbound.clone(), scope));
        Value::Unbound(unbound)
    }
}

impl Carried<'_> {
    /// Releases every handle and ends every definition, as an answer never handed to its caller must.
    fn release_all(&self) {
        for handle in &self.handles {
            handle.release();
        }
        for (definition, _) in &self.definitions {
            definition.end_carried();
        }
        for (unbound, _) in &self.unbound {
            unbound.end_carried();
        }
    }

    fn carries_nothing(&self) -> bool {
        self.definitions.is_empty() && self.unbound.is_empty()
    }

    /// Keeps an answer that carried a definition, its blocks freed at its end, and ties each definition to it.
    fn keep(self, blocks: KeptBlocks) -> Arc<KeptAnswer> {
        let scopes = self
            .definitions
            .iter()
            .map(|(_, scope)| scope)
            .chain(self.unbound.iter().map(|(_, scope)| scope))
            .cloned()
            .collect();
        let kept = KeptAnswer::keep(self.target.holdings, scopes, blocks);
        for (definition, _) in &self.definitions {
            definition.kept_by(kept.clone());
        }
        for (unbound, _) in &self.unbound {
            unbound.kept_by(kept.clone());
        }
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Answer, DescribedDefinition};
    use crate::host::ContractsReader;
    use crate::host::description::beside::UnboundRefusal;
    use crate::host::description::described::Description;

    struct NoNested;

    impl CarriedBinder for NoNested {
        fn bind_carried(
            &self,
            type_name: &str,
            _: usize,
        ) -> Result<(BoundDefinition, Arc<CarriedScope>), String> {
            Err(format!("no {type_name} is nested"))
        }
    }

    struct Refuses;

    impl ContractsReader for Refuses {
        fn read(
            &self,
            _: &std::ffi::CStr,
        ) -> Result<Box<dyn crate::host::LibraryContracts>, Answer> {
            unreachable!("no library is loaded here")
        }

        fn check_description(&self, _: &DescribedDefinition) -> Result<(), Answer> {
            Err(Answer::Mistake("refused".to_owned()))
        }
    }

    #[test]
    fn an_answer_never_handed_to_its_caller_ends_every_definition_it_left_unbound() {
        let layouts = Layouts::new(&Description {
            revision: 0,
            address: 0,
            definition: "none".to_owned(),
            types: Vec::new(),
            enums: Vec::new(),
            operations: Vec::new(),
            blocking: Vec::new(),
            cancelled: Vec::new(),
            cancelling: Vec::new(),
            definitions: Vec::new(),
        })
        .expect("an empty description lays out");
        let releases = BTreeMap::new();
        let holdings = Holdings::of_a_library();
        let calls = DescriptionCalls::new(0, Mapping::Unowned, Holdings::of_a_library());
        let target = CallTarget {
            layouts: &layouts,
            calls: &calls,
            definition: 0,
            function: 0,
            releases: &releases,
            mapping: &Mapping::Unowned,
            holdings: &holdings,
            carrier: &NoNested,
        };
        let mut carried = Carried {
            target: &target,
            handles: Vec::new(),
            definitions: Vec::new(),
            unbound: Vec::new(),
        };
        let Value::Unbound(unbound) = carried.described_beside(0x1000, 0x2000) else {
            panic!("a definition described beside it is read unbound")
        };
        carried.release_all();
        assert!(matches!(
            unbound.bind(&Refuses),
            Err(UnboundRefusal::AnswerEnded)
        ));
    }
}
