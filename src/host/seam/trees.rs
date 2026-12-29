//! A value tree as bytes, the form a method's arguments and its answer cross the seam in: one tag byte per node, a
//! number as its eight little-endian bytes, and a text, a list or a record led by its length as eight little-endian
//! bytes. A definition crosses as the address of its C struct and of its description, which the far side binds, or,
//! for methods a plugin answers as one, as the address of the object its side keeps and the methods' names. No JSON
//! crosses the seam, as no JSON crosses a C boundary of weivel's.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use super::abi::Answering;
use crate::core::Answer;
use crate::host::description::{Tree, TreeDefinition, WeakBoundDefinition};
use crate::host::methods::{MethodFailure, MethodResult, Methods};

const ANSWERED_NOTHING: u64 = 0;
const ANSWERED_A_TREE: u64 = 1;
const FAILED: u64 = 2;
const OUTCOME_UNKNOWN: u64 = 3;

const NULL: u8 = 0;
const FALSE: u8 = 1;
const TRUE: u8 = 2;
const NUMBER: u8 = 3;
const TEXT: u8 = 4;
const LIST: u8 = 5;
const RECORD: u8 = 6;
const DEFINITION: u8 = 7;
const METHODS: u8 = 8;

/// A definition as it crosses the seam.
pub(super) enum CrossedDefinition {
    /// A C definition at `address`, described by the description at `description`.
    Struct { address: usize, description: usize },
    /// Methods the plugin's side keeps at `address`, offering `names`.
    Methods { address: usize, names: Vec<String> },
}

impl CrossedDefinition {
    /// The address its side keeps it by.
    pub(super) fn address(&self) -> usize {
        match self {
            CrossedDefinition::Struct { address, .. }
            | CrossedDefinition::Methods { address, .. } => *address,
        }
    }
}

/// What one side makes of the definitions a tree carries across the seam: how its own cross, kept alive as long as
/// they must be, and what one crossing to it becomes.
pub(super) trait SeamDefinitions {
    fn crossing(&self, definition: &TreeDefinition) -> Result<CrossedDefinition, String>;
    fn arrived(&self, crossed: CrossedDefinition) -> Result<TreeDefinition, String>;
    /// Undoes one crossing of its own definition at `address` that never crossed, its tree's encoding having failed.
    fn uncross(&self, address: usize);
}

/// A C definition as it crosses: a bound one or one made in Rust; none for methods, which cross by the address their
/// side keeps them at.
pub(super) fn struct_crossing(definition: &TreeDefinition) -> Option<CrossedDefinition> {
    match definition {
        TreeDefinition::Bound(bound) => Some(CrossedDefinition::Struct {
            address: bound.address(),
            description: bound.description_address(),
        }),
        TreeDefinition::Handed(handed) => Some(CrossedDefinition::Struct {
            address: handed.address(),
            description: handed.description_address(),
        }),
        TreeDefinition::Methods(_) => None,
    }
}

/// How many crossings of one definition a side's stand-in of it stands for, told to the side that crossed it, all at
/// once, when the last part of the stand-in is dropped.
pub(super) struct CrossingCount {
    crossings: AtomicU64,
    release: Box<dyn Fn(u64) + Send + Sync>,
}

impl Drop for CrossingCount {
    fn drop(&mut self) {
        (self.release)(self.crossings.load(Ordering::Acquire));
    }
}

#[derive(Clone)]
enum StandIn {
    Bound(WeakBoundDefinition),
    Methods(Weak<Methods>),
}

impl StandIn {
    fn of(definition: &TreeDefinition) -> Option<StandIn> {
        match definition {
            TreeDefinition::Bound(bound) => Some(StandIn::Bound(bound.downgrade())),
            TreeDefinition::Methods(methods) => Some(StandIn::Methods(Arc::downgrade(methods))),
            TreeDefinition::Handed(_) => None,
        }
    }

    fn upgrade(&self) -> Option<TreeDefinition> {
        match self {
            StandIn::Bound(bound) => bound.upgrade().map(TreeDefinition::Bound),
            StandIn::Methods(methods) => methods.upgrade().map(TreeDefinition::Methods),
        }
    }
}

/// One stand-in per address the far side crossed, counting each crossing it read, as the wire keeps one per id (spec
/// 9.3), so a definition handed twice is the same stand-in, and comparing or unsubscribing by it works as in one
/// process. Once the stand-in is gone, the next crossing of that address makes a new one counted from 1.
#[derive(Default)]
pub(super) struct StandIns {
    by_address: Mutex<HashMap<usize, (Weak<CrossingCount>, StandIn)>>,
}

impl StandIns {
    /// The stand-in of the definition crossed at `address`: the one standing now, counted once more, or the one
    /// `make` makes holding a count of 1 that `release` is told of; `release` is told of the crossing when `make` fails.
    pub(super) fn arrived(
        &self,
        address: usize,
        release: impl Fn(u64) + Send + Sync + 'static,
        make: impl FnOnce(Arc<CrossingCount>) -> Result<TreeDefinition, String>,
    ) -> Result<TreeDefinition, String> {
        let mut standing = self
            .by_address
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        standing.retain(|_, (count, _)| count.strong_count() > 0);
        if let Some((count, stand_in)) = standing.get(&address)
            && let (Some(count), Some(definition)) = (count.upgrade(), stand_in.upgrade())
        {
            count.crossings.fetch_add(1, Ordering::AcqRel);
            return Ok(definition);
        }
        let count = Arc::new(CrossingCount {
            crossings: AtomicU64::new(1),
            release: Box::new(release),
        });
        let definition = make(count.clone())?;
        if let Some(stand_in) = StandIn::of(&definition) {
            standing.insert(address, (Arc::downgrade(&count), stand_in));
        }
        Ok(definition)
    }
}

/// A side that carries no definition across: every one is refused.
#[cfg(test)]
pub(super) struct NoDefinitions;

#[cfg(test)]
const NO_DEFINITIONS: &str =
    "a definition crosses the seam only in a call between a plugin's object and its host";

#[cfg(test)]
impl SeamDefinitions for NoDefinitions {
    fn crossing(&self, _: &TreeDefinition) -> Result<CrossedDefinition, String> {
        Err(NO_DEFINITIONS.to_owned())
    }

    fn arrived(&self, _: CrossedDefinition) -> Result<TreeDefinition, String> {
        Err(NO_DEFINITIONS.to_owned())
    }

    fn uncross(&self, _: usize) {}
}

/// The deepest a tree crossing the seam may nest, the root its first level: the standard's JSON reader's own limit, so
/// every tree a document holds crosses, and so a hostile or broken one never overflows a thread's stack, its encoding,
/// its decoding and its drop each recursing once per level.
pub(super) const DEPTH_LIMIT: usize = 256;

fn too_deep() -> String {
    format!("a value tree crossing the seam nests deeper than {DEPTH_LIMIT} levels")
}

/// `tree` in the seam's encoding, refusing one nested deeper than the limit; a refused tree crosses none of its
/// definitions, each one counted before the refusal undone.
pub(super) fn encode(tree: &Tree, definitions: &dyn SeamDefinitions) -> Result<Vec<u8>, String> {
    let mut encoding = Encoding {
        bytes: Vec::new(),
        crossed: Vec::new(),
        definitions,
    };
    match encoding.tree(tree, 1) {
        Ok(()) => Ok(encoding.bytes),
        Err(refused) => {
            for address in encoding.crossed {
                definitions.uncross(address);
            }
            Err(refused)
        }
    }
}

/// A tree being encoded: its bytes so far, and the address of each definition it counted a crossing of.
struct Encoding<'a> {
    bytes: Vec<u8>,
    crossed: Vec<usize>,
    definitions: &'a dyn SeamDefinitions,
}

fn encode_length(length: usize, bytes: &mut Vec<u8>) {
    bytes.extend_from_slice(&(length as u64).to_le_bytes());
}

fn encode_text(text: &str, bytes: &mut Vec<u8>) {
    encode_length(text.len(), bytes);
    bytes.extend_from_slice(text.as_bytes());
}

impl Encoding<'_> {
    fn definition(&mut self, definition: &TreeDefinition) -> Result<(), String> {
        let crossed = self.definitions.crossing(definition)?;
        self.crossed.push(crossed.address());
        encode_definition(crossed, &mut self.bytes);
        Ok(())
    }

    fn tree(&mut self, tree: &Tree, depth: usize) -> Result<(), String> {
        if depth > DEPTH_LIMIT {
            return Err(too_deep());
        }
        let bytes = &mut self.bytes;
        match tree {
            Tree::Null => bytes.push(NULL),
            Tree::Boolean(false) => bytes.push(FALSE),
            Tree::Boolean(true) => bytes.push(TRUE),
            Tree::Number(number) => {
                bytes.push(NUMBER);
                bytes.extend_from_slice(&number.to_le_bytes());
            }
            Tree::Text(text) => {
                bytes.push(TEXT);
                encode_text(text, bytes);
            }
            Tree::List(items) => {
                bytes.push(LIST);
                encode_length(items.len(), bytes);
                for item in items {
                    self.tree(item, depth + 1)?;
                }
            }
            Tree::Record(entries) => {
                bytes.push(RECORD);
                encode_length(entries.len(), bytes);
                for (key, value) in entries {
                    encode_text(key, &mut self.bytes);
                    self.tree(value, depth + 1)?;
                }
            }
            Tree::Definition(definition) => self.definition(definition)?,
        }
        Ok(())
    }
}

fn encode_definition(crossed: CrossedDefinition, bytes: &mut Vec<u8>) {
    match crossed {
        CrossedDefinition::Struct {
            address,
            description,
        } => {
            bytes.push(DEFINITION);
            encode_length(address, bytes);
            encode_length(description, bytes);
        }
        CrossedDefinition::Methods { address, names } => {
            bytes.push(METHODS);
            encode_length(address, bytes);
            encode_length(names.len(), bytes);
            names.iter().for_each(|name| encode_text(name, bytes));
        }
    }
}

/// Reads one tree in the seam's encoding, refusing bytes that do not hold exactly one. A refused tree is walked to the
/// end of what can still be read, so every definition it carries arrives and is let go of at once, as none of it is
/// handed on.
pub(super) fn decode(bytes: &[u8], definitions: &dyn SeamDefinitions) -> Result<Tree, String> {
    let mut reading = Reading {
        bytes,
        at: 0,
        definitions,
        broken: false,
    };
    let tree = reading.tree(1)?;
    if reading.at != bytes.len() {
        drop(tree);
        reading.walks_the_rest();
        return Err("a value tree crossed the seam with bytes after it".to_owned());
    }
    Ok(tree)
}

struct Reading<'a> {
    bytes: &'a [u8],
    at: usize,
    definitions: &'a dyn SeamDefinitions,
    /// Whether the bytes stopped reading as a tree, past which nothing more is read.
    broken: bool,
}

impl Reading<'_> {
    fn breaks(&mut self, failure: &str) -> String {
        self.broken = true;
        format!("a value tree crossed the seam {failure}")
    }

    fn take(&mut self, count: usize) -> Result<&[u8], String> {
        let Some(end) = self
            .at
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
        else {
            return Err(self.breaks("cut short"));
        };
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }

    fn eight(&mut self) -> Result<[u8; 8], String> {
        let mut word = [0; 8];
        word.copy_from_slice(self.take(8)?);
        Ok(word)
    }

    fn word(&mut self) -> Result<usize, String> {
        Ok(u64::from_le_bytes(self.eight()?) as usize)
    }

    fn length(&mut self) -> Result<usize, String> {
        let length = u64::from_le_bytes(self.eight()?);
        let left = (self.bytes.len() - self.at) as u64;
        if length > left {
            return Err(self.breaks("with a length past its end"));
        }
        Ok(length as usize)
    }

    fn text(&mut self) -> Result<String, String> {
        let length = self.length()?;
        String::from_utf8(self.take(length)?.to_vec())
            .map_err(|_| self.breaks("with a text that is not UTF-8"))
    }

    /// The tree at the reading's place; on a refusal inside a list or a record, the rest of it is still read and
    /// dropped, and a tree past the depth limit is walked without recursing, so no definition in it is left unread.
    fn tree(&mut self, depth: usize) -> Result<Tree, String> {
        if depth > DEPTH_LIMIT {
            self.walks_one()?;
            return Err(too_deep());
        }
        match self.take(1)?[0] {
            LIST => {
                let count = self.length()?;
                let mut refused = None;
                let mut items = Vec::new();
                for _ in 0..count {
                    match self.tree(depth + 1) {
                        Ok(item) => items.push(item),
                        Err(failure) if self.broken => return Err(failure),
                        Err(failure) => {
                            refused.get_or_insert(failure);
                        }
                    }
                }
                refused.map_or(Ok(Tree::List(items)), Err)
            }
            RECORD => {
                let count = self.length()?;
                let mut refused = None;
                let mut members = Vec::new();
                for _ in 0..count {
                    let key = self.text()?;
                    match self.tree(depth + 1) {
                        Ok(value) => members.push((key, value)),
                        Err(failure) if self.broken => return Err(failure),
                        Err(failure) => {
                            refused.get_or_insert(failure);
                        }
                    }
                }
                refused.map_or(Ok(Tree::Record(members)), Err)
            }
            tag => self.leaf(tag),
        }
    }

    fn leaf(&mut self, tag: u8) -> Result<Tree, String> {
        match tag {
            NULL => Ok(Tree::Null),
            FALSE => Ok(Tree::Boolean(false)),
            TRUE => Ok(Tree::Boolean(true)),
            NUMBER => Ok(Tree::Number(f64::from_le_bytes(self.eight()?))),
            TEXT => Ok(Tree::Text(self.text()?)),
            DEFINITION => {
                let address = self.word()?;
                let description = self.word()?;
                self.definitions
                    .arrived(CrossedDefinition::Struct {
                        address,
                        description,
                    })
                    .map(Tree::Definition)
            }
            METHODS => {
                let address = self.word()?;
                let count = self.length()?;
                let names = (0..count).map(|_| self.text()).collect::<Result<_, _>>()?;
                self.definitions
                    .arrived(CrossedDefinition::Methods { address, names })
                    .map(Tree::Definition)
            }
            other => Err(self.breaks(&format!("with the unknown tag {other}"))),
        }
    }

    /// Reads one tree at any depth with no recursion, dropping all of it.
    fn walks_one(&mut self) -> Result<(), String> {
        let mut open: Vec<(usize, bool)> = Vec::new();
        loop {
            match self.take(1)?[0] {
                LIST => open.push((self.length()?, false)),
                RECORD => open.push((self.length()?, true)),
                tag => drop(self.leaf(tag)),
            }
            if self.broken {
                return Err("a value tree crossed the seam unreadable".to_owned());
            }
            loop {
                match open.last_mut() {
                    None => return Ok(()),
                    Some((0, _)) => {
                        open.pop();
                    }
                    Some((left, is_record)) => {
                        *left -= 1;
                        if *is_record {
                            self.text()?;
                        }
                        break;
                    }
                }
            }
        }
    }

    /// Reads every tree left until the bytes end or can no longer be read, dropping all of them.
    fn walks_the_rest(&mut self) {
        while self.at < self.bytes.len() && self.walks_one().is_ok() {}
    }
}

/// How a method the other side called ended, as the seam answers it; a name it does not offer answers absent.
pub(super) fn answering_of(
    result: Option<MethodResult>,
    definitions: &dyn SeamDefinitions,
) -> Result<Answering, Answer> {
    match result.ok_or(Answer::Absent)? {
        Ok(None) => Ok(Answering {
            number: ANSWERED_NOTHING,
            ..Answering::default()
        }),
        Ok(Some(tree)) => match encode(&tree, definitions) {
            Ok(bytes) => Ok(Answering {
                number: ANSWERED_A_TREE,
                bytes,
                ..Answering::default()
            }),
            Err(why) => Ok(failed(&MethodFailure::OutcomeUnknown(format!(
                "the method answered what cannot cross: {why}"
            )))),
        },
        Err(failure) => Ok(failed(&failure)),
    }
}

fn failed(failure: &MethodFailure) -> Answering {
    let (number, why) = match failure {
        MethodFailure::Refused(why) => (FAILED, why),
        MethodFailure::OutcomeUnknown(why) => (OUTCOME_UNKNOWN, why),
    };
    Answering {
        number,
        texts: vec![why.clone()],
        ..Answering::default()
    }
}

/// How the method `name` called across the seam ended, read from what the other side answered.
pub(super) fn result_of(
    answered: Result<Answering, Answer>,
    name: &str,
    definitions: &dyn SeamDefinitions,
) -> MethodResult {
    let answered = match answered {
        Ok(answered) => answered,
        Err(Answer::Defect(why)) => {
            return Err(MethodFailure::OutcomeUnknown(format!(
                "the method {name} was called and answered nothing: {why}"
            )));
        }
        Err(Answer::Absent) => return Err(format!("the plugin offers no method {name}").into()),
        Err(failure) => {
            return Err(format!("the method {name} could not be called: {failure}").into());
        }
    };
    match answered.number {
        ANSWERED_NOTHING => Ok(None),
        ANSWERED_A_TREE => decode(&answered.bytes, definitions)
            .map(Some)
            .map_err(MethodFailure::OutcomeUnknown),
        number => {
            let why = answered.texts.into_iter().next().unwrap_or_default();
            Err(match number {
                FAILED => MethodFailure::Refused(why),
                _ => MethodFailure::OutcomeUnknown(why),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_reads_back_as_it_was_written_with_its_record_order_kept() {
        let tree = Tree::Record(vec![
            ("user".to_owned(), Tree::Text("someone".to_owned())),
            ("remember".to_owned(), Tree::Boolean(true)),
            (
                "list".to_owned(),
                Tree::List(vec![Tree::Null, Tree::Number(-2.5), Tree::Boolean(false)]),
            ),
        ]);
        assert_eq!(
            decode(&encode(&tree, &NoDefinitions).unwrap(), &NoDefinitions),
            Ok(tree)
        );
    }

    /// Crosses methods as the address 16 and its names, and tells what crossed back as the names it read.
    struct Told(std::sync::Mutex<Vec<String>>);

    impl SeamDefinitions for Told {
        fn crossing(&self, definition: &TreeDefinition) -> Result<CrossedDefinition, String> {
            match definition {
                TreeDefinition::Methods(methods) => Ok(CrossedDefinition::Methods {
                    address: 16,
                    names: methods.names(),
                }),
                _ => Err("only methods cross here".to_owned()),
            }
        }

        fn arrived(&self, crossed: CrossedDefinition) -> Result<TreeDefinition, String> {
            let CrossedDefinition::Methods { address, names } = crossed else {
                return Err("a struct crossed".to_owned());
            };
            self.0
                .lock()
                .unwrap()
                .push(format!("{address} {}", names.join(" ")));
            Ok(TreeDefinition::Methods(std::sync::Arc::default()))
        }

        fn uncross(&self, _: usize) {}
    }

    #[test]
    fn a_definition_crosses_as_what_its_side_makes_of_it_and_nothing_else_carries_one() {
        let methods = crate::host::Methods::new()
            .with("hear", |_| Ok(None))
            .with("wake", |_| Ok(None));
        let tree = Tree::Record(vec![(
            "heard".to_owned(),
            Tree::Definition(TreeDefinition::Methods(std::sync::Arc::new(methods))),
        )]);
        let told = Told(std::sync::Mutex::default());
        let read = decode(&encode(&tree, &told).unwrap(), &told).unwrap();
        assert!(
            matches!(&read, Tree::Record(members) if matches!(members[0].1, Tree::Definition(_)))
        );
        assert_eq!(*told.0.lock().unwrap(), vec!["16 hear wake".to_owned()]);
        assert!(encode(&tree, &NoDefinitions).is_err());
        assert!(decode(&encode(&tree, &told).unwrap(), &NoDefinitions).is_err());
    }

    #[test]
    fn bytes_cut_short_or_past_one_tree_are_refused() {
        let bytes = encode(&Tree::Text("long enough".to_owned()), &NoDefinitions).unwrap();
        assert!(decode(&bytes[..bytes.len() - 1], &NoDefinitions).is_err());
        let mut longer = bytes.clone();
        longer.push(NULL);
        assert!(decode(&longer, &NoDefinitions).is_err());
    }

    fn nested(levels: usize) -> Tree {
        (1..levels).fold(Tree::Null, |inner, _| Tree::List(vec![inner]))
    }

    /// The bytes of `levels` nested lists, written by hand, so a depth past the limit can be handed to the decoder.
    fn nested_bytes(levels: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        for _ in 1..levels {
            bytes.push(LIST);
            bytes.extend_from_slice(&1_u64.to_le_bytes());
        }
        bytes.push(NULL);
        bytes
    }

    #[test]
    fn a_tree_at_the_limit_crosses_on_a_two_megabyte_thread_and_one_past_it_is_refused() {
        let crossed = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let tree = nested(DEPTH_LIMIT);
                let bytes = encode(&tree, &NoDefinitions).expect("a tree at the limit encodes");
                let read = decode(&bytes, &NoDefinitions).expect("a tree at the limit decodes");
                let same = read == tree;
                drop((tree, read));
                let refused_encode = encode(&nested(DEPTH_LIMIT + 1), &NoDefinitions).is_err();
                let refused_decode =
                    decode(&nested_bytes(DEPTH_LIMIT + 1), &NoDefinitions).is_err();
                let deep_refused = decode(&nested_bytes(100_000), &NoDefinitions).is_err();
                (same, refused_encode, refused_decode, deep_refused)
            })
            .expect("the thread starts")
            .join()
            .expect("nothing overflows the thread's stack");
        assert_eq!(crossed, (true, true, true, true));
    }

    /// Records the address of each definition that arrives, refusing the one at 99 as a side that cannot bind it does.
    #[derive(Default)]
    struct Arrivals(std::sync::Mutex<Vec<usize>>);

    impl SeamDefinitions for Arrivals {
        fn crossing(&self, _: &TreeDefinition) -> Result<CrossedDefinition, String> {
            Err("nothing crosses out here".to_owned())
        }

        fn arrived(&self, crossed: CrossedDefinition) -> Result<TreeDefinition, String> {
            self.0.lock().unwrap().push(crossed.address());
            match crossed.address() {
                99 => Err("the definition at 99 cannot be bound".to_owned()),
                _ => Ok(TreeDefinition::Methods(std::sync::Arc::default())),
            }
        }

        fn uncross(&self, _: usize) {}
    }

    fn methods_bytes(address: usize, bytes: &mut Vec<u8>) {
        bytes.push(METHODS);
        bytes.extend_from_slice(&(address as u64).to_le_bytes());
        bytes.extend_from_slice(&0_u64.to_le_bytes());
    }

    fn list_header(count: u64, bytes: &mut Vec<u8>) {
        bytes.push(LIST);
        bytes.extend_from_slice(&count.to_le_bytes());
    }

    #[test]
    fn a_refused_tree_still_reads_every_definition_after_its_refusal_and_inside_what_is_too_deep() {
        let mut bytes = Vec::new();
        list_header(3, &mut bytes);
        methods_bytes(99, &mut bytes);
        methods_bytes(2, &mut bytes);
        for _ in 0..DEPTH_LIMIT {
            list_header(1, &mut bytes);
        }
        methods_bytes(3, &mut bytes);
        let arrivals = Arrivals::default();
        assert!(decode(&bytes, &arrivals).is_err());
        assert_eq!(*arrivals.0.lock().unwrap(), vec![99, 2, 3]);
    }

    #[test]
    fn bytes_after_a_tree_are_read_for_the_definitions_they_carry() {
        let mut bytes = vec![NULL];
        methods_bytes(4, &mut bytes);
        let arrivals = Arrivals::default();
        assert!(decode(&bytes, &arrivals).is_err());
        assert_eq!(*arrivals.0.lock().unwrap(), vec![4]);
    }
}
