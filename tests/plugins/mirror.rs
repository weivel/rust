//! The standard's `described` test library's mirror and walker as contracts a Rust plugin provides made of `Methods`,
//! served across HOST_NATIVE, and the steps a consuming plugin makes through the first implementation it reaches: each
//! step one kind a contract carries, its line saying what came back.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use weivel_rust::context::Context;
use weivel_rust::host::{
    BoundDefinition, DescribedAnswer, DescribedCallError, HandedOperations, Inputs, Members,
    MethodResult, Methods, Tree, TreeDefinition, Value,
};
use weivel_rust::standard::Json;

pub const MIRRORING_ID: &str = "described.mirroring";
pub const WALKING_ID: &str = "described.walking";
pub const SUBSCRIPTIONS_ID: &str = "wire.subscriptions";
/// The key whose outcome the library says nobody knows.
const LOST_KEY: &str = "lost";
const COUNTER_START: f64 = 1000.0;
const COUNTER_REFUSED_AMOUNT: f64 = 13.0;
const HEARD_ON_SUBSCRIBING: u64 = 7;
const SHADE_LIGHT: f64 = 1.0;
const SHADE_DARK: f64 = 2.0;

fn member<'a>(arguments: Option<&'a Tree>, key: &str) -> Option<&'a Tree> {
    match arguments {
        Some(Tree::Record(members)) => members
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn number_of(tree: Option<&Tree>) -> f64 {
    match tree {
        Some(Tree::Number(number)) => *number,
        _ => 0.0,
    }
}

fn answer(key: &str, value: Tree) -> MethodResult {
    Ok(Some(Tree::Record(vec![(key.to_owned(), value)])))
}

fn label_of(sample: Option<&Tree>) -> Option<&str> {
    match member(sample, "label") {
        Some(Tree::Text(label)) => Some(label),
        _ => None,
    }
}

fn nodes_in(tree: &Tree) -> f64 {
    1.0 + match tree {
        Tree::List(items) => items.iter().map(nodes_in).sum(),
        Tree::Record(entries) => entries.iter().map(|(_, value)| nodes_in(value)).sum(),
        _ => 0.0,
    }
}

/// A copy of `node`, each node's depth set to how many pointers lie between it and the root.
fn outlined(node: &Tree, depth: f64) -> Tree {
    let Tree::Record(entries) = node else {
        return node.clone();
    };
    let mut copied = Vec::new();
    for (key, value) in entries {
        let value = match key.as_str() {
            "next" => outlined(value, depth + 1.0),
            "content" => match value {
                Tree::List(items) => Tree::List(
                    items
                        .iter()
                        .map(|item| outlined(item, depth + 1.0))
                        .collect(),
                ),
                other => other.clone(),
            },
            "depth" => continue,
            _ => value.clone(),
        };
        copied.push((key.clone(), value));
    }
    copied.push(("depth".to_owned(), Tree::Number(depth)));
    Tree::Record(copied)
}

/// The mirror's operations by name: each answers from its inputs alone, as the library does, but for the key `lost`,
/// which it asks `library`, the library's own mirror, when it has one.
pub fn mirror_methods(library: Option<BoundDefinition>) -> Methods {
    Methods::new()
        .with("negate", |arguments| {
            answer(
                "negated",
                Tree::Number(-number_of(member(arguments, "number"))),
            )
        })
        .with("halve", |arguments| {
            answer(
                "half",
                Tree::Number(number_of(member(arguments, "number")) / 2.0),
            )
        })
        .with("invert", |arguments| {
            let flags = number_of(member(arguments, "flags")) as u32;
            answer("inverted", Tree::Number(f64::from(!flags)))
        })
        .with("swap_shade", |arguments| {
            let shade = number_of(member(arguments, "shade"));
            let other = if shade == SHADE_LIGHT {
                SHADE_DARK
            } else {
                SHADE_LIGHT
            };
            answer("other", Tree::Number(other))
        })
        .with("grow", |arguments| {
            answer(
                "grown",
                Tree::Number(number_of(member(arguments, "amount")) + 1.0),
            )
        })
        .with("find", move |arguments| match member(arguments, "key") {
            Some(Tree::Text(key)) if key == "alpha" => {
                answer("found", Tree::Text("the first letter".to_owned()))
            }
            Some(Tree::Text(key)) if key == LOST_KEY => {
                let library = library.as_ref().ok_or("no library was asked")?;
                library.call("find", &input("key", Value::Text(Some(key.clone()))))?;
                Ok(None)
            }
            Some(Tree::Text(key)) if key == "refuse" => Err("refused on purpose".into()),
            _ => Ok(None),
        })
        .with("measure", |arguments| {
            let sum = match member(arguments, "bytes") {
                Some(Tree::List(bytes)) => bytes.iter().map(|byte| number_of(Some(byte))).sum(),
                _ => 0.0,
            };
            answer("sum", Tree::Number(sum))
        })
        .with("weigh", |arguments| {
            let nodes = member(arguments, "value").map_or(0.0, nodes_in);
            answer("nodes", Tree::Number(nodes))
        })
        .with("reflect", |arguments| {
            let sample = member(arguments, "sample");
            if label_of(sample) == Some("refuse") {
                return Err("the sample asked to be refused".into());
            }
            let sample = sample.cloned().unwrap_or(Tree::Null);
            answer(
                "reflection",
                Tree::Record(vec![("sample".to_owned(), sample)]),
            )
        })
        .with("tree", |arguments| {
            let sample = member(arguments, "sample");
            let label = label_of(sample).map_or(Tree::Null, |label| Tree::Text(label.to_owned()));
            let tags = member(sample, "tags")
                .cloned()
                .unwrap_or(Tree::List(Vec::new()));
            let ratio = member(sample, "ratio")
                .cloned()
                .unwrap_or(Tree::Number(0.0));
            let held = member(sample, "held").cloned().unwrap_or(Tree::Null);
            answer(
                "tree",
                Tree::Record(vec![
                    ("label".to_owned(), label),
                    ("tags".to_owned(), tags),
                    ("ratio".to_owned(), ratio),
                    ("held".to_owned(), held),
                ]),
            )
        })
        .with("outline", |arguments| {
            let node = member(arguments, "node").cloned().unwrap_or(Tree::Null);
            answer(
                "copy",
                Tree::Record(vec![("root".to_owned(), outlined(&node, 0.0))]),
            )
        })
        .with("count_releases", |_| {
            answer("releases", Tree::Record(Vec::new()))
        })
        .with("release_reflection", |_| Ok(None))
        .with("release_tree", |_| Ok(None))
        .with("release_refusal", |_| Ok(None))
        .with("release_outline", |_| Ok(None))
}

/// The walks a walker opened, by the handle it answered for each.
#[derive(Default)]
struct Walks {
    starts: BTreeMap<u64, f64>,
    next: u64,
}

/// The counter the walker lends, one for every loan, as the library's is one static definition.
fn counter_methods() -> Methods {
    Methods::new()
        .with("add", |arguments| {
            let amount = number_of(member(arguments, "amount"));
            if amount == COUNTER_REFUSED_AMOUNT {
                return Err(format!("the counter refuses {amount}").into());
            }
            answer("total", Tree::Number(COUNTER_START + amount))
        })
        .with("release_refusal", |_| Ok(None))
}

/// The walker's operations by name.
pub fn walker_methods() -> Methods {
    let counter = Arc::new(counter_methods());
    let walks = Arc::new(Mutex::new(Walks {
        next: 1,
        ..Walks::default()
    }));
    let (opening, using, visiting, releasing) =
        (walks.clone(), walks.clone(), walks.clone(), walks);
    let start_of = |walks: &Mutex<Walks>, cursor: Option<&Tree>| {
        let cursor = number_of(cursor) as u64;
        walks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .starts
            .get(&cursor)
            .copied()
            .ok_or_else(|| format!("no walk is open at {cursor}"))
    };
    Methods::new()
        .with("open", move |arguments| {
            let mut walks = opening
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let cursor = walks.next;
            walks.next += 1;
            walks
                .starts
                .insert(cursor, number_of(member(arguments, "start")));
            answer("cursor", Tree::Number(cursor as f64))
        })
        .with("use", move |arguments| {
            answer(
                "start",
                Tree::Number(start_of(&using, member(arguments, "cursor"))?),
            )
        })
        .with("visit", move |arguments| {
            let visit = member(arguments, "visit");
            let start = start_of(&visiting, member(visit, "cursor"))?;
            let steps: f64 = match member(visit, "steps") {
                Some(Tree::List(steps)) => steps.iter().map(|step| number_of(Some(step))).sum(),
                _ => 0.0,
            };
            answer(
                "position",
                Tree::Number(start + number_of(member(visit, "skip")) + steps),
            )
        })
        .with("release_cursor", move |arguments| {
            let cursor = number_of(member(arguments, "cursor")) as u64;
            releasing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .starts
                .remove(&cursor);
            Ok(None)
        })
        .with("release_refusal", |_| Ok(None))
        .with("lend", move |_| {
            let counter = TreeDefinition::Methods(counter.clone());
            answer(
                "loan",
                Tree::Record(vec![("counter".to_owned(), Tree::Definition(counter))]),
            )
        })
        .with("wait", |arguments| {
            answer(
                "waited",
                member(arguments, "ticks")
                    .cloned()
                    .unwrap_or(Tree::Number(0.0)),
            )
        })
}

/// The subscriptions' operations by name: `subscribe` calls the listener it is handed at once and holds it until its
/// subscription is released, telling `told` of each release.
pub fn subscriptions_methods(told: impl Fn(&str) + Send + Sync + 'static) -> Methods {
    let held: Arc<Mutex<(u64, BTreeMap<u64, BoundDefinition>)>> = Arc::default();
    let releasing = held.clone();
    Methods::new()
        .with("subscribe", move |arguments| {
            let Some(Tree::Definition(TreeDefinition::Bound(listener))) =
                member(arguments, "heard")
            else {
                return Err("subscribe was handed no bound listener".into());
            };
            listener.call("hear", &input("value", Value::U64(HEARD_ON_SUBSCRIBING)))?;
            let mut held = held.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            held.0 += 1;
            let subscription = held.0;
            held.1.insert(subscription, listener.clone());
            answer("answered", Tree::Number(subscription as f64))
        })
        .with("release_subscription", move |arguments| {
            let subscription = number_of(member(arguments, "answered")) as u64;
            let released = releasing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .1
                .remove(&subscription);
            if released.is_some() {
                told(&format!("released subscription {subscription}"));
            }
            Ok(None)
        })
}

fn reached(context: &Context, capability: &str) -> Option<BoundDefinition> {
    context
        .implementations(capability)
        .ok()?
        .into_iter()
        .find_map(|object| object.downcast_ref::<BoundDefinition>().cloned())
}

fn one(answered: Result<DescribedAnswer, DescribedCallError>, name: &str) -> Result<Value, String> {
    match answered {
        Ok(DescribedAnswer::Answered(answers)) => answers
            .values()
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no {name} was answered")),
        Ok(DescribedAnswer::None) => Err("NONE".to_owned()),
        Err(refused) => Err(format!("refused: {}", refused.detail.unwrap_or_default())),
    }
}

fn shown(value: Result<Value, String>) -> String {
    match value {
        Ok(Value::U32(number)) => number.to_string(),
        Ok(Value::U64(number)) => number.to_string(),
        Ok(Value::I64(number)) => number.to_string(),
        Ok(Value::Size(number)) => number.to_string(),
        Ok(Value::F64(number)) => number.to_string(),
        Ok(Value::Text(Some(text))) => text,
        Ok(other) => format!("{other:?}"),
        Err(why) => why,
    }
}

fn input(name: &str, value: Value) -> Inputs {
    Inputs::from([(name.to_owned(), value)])
}

fn scalars(mirror: &BoundDefinition) -> String {
    let negated = one(
        mirror.call("negate", &input("number", Value::I64(-7))),
        "negated",
    );
    let half = one(
        mirror.call("halve", &input("number", Value::F64(2.5))),
        "half",
    );
    let inverted = one(
        mirror.call("invert", &input("flags", Value::U32(5))),
        "inverted",
    );
    let other = one(
        mirror.call("swap_shade", &input("shade", Value::U32(1))),
        "other",
    );
    let grown = one(
        mirror.call("grow", &input("amount", Value::Size(41))),
        "grown",
    );
    format!(
        "mirrored scalars {} {} {} {} {}",
        shown(negated),
        shown(half),
        shown(inverted),
        shown(other),
        shown(grown)
    )
}

fn point(label: &str, x: i64, y: f64) -> Value {
    Value::Struct(Members::from([
        ("label", Value::Text(Some(label.to_owned()))),
        ("x", Value::I64(x)),
        ("y", Value::F64(y)),
    ]))
}

/// A sample holding every member kind the mirror reads, none of it NULL, each number one a double holds exactly.
fn sample(label: &str) -> Members {
    let held = Tree::Record(vec![
        ("on".to_owned(), Tree::Boolean(true)),
        (
            "items".to_owned(),
            Tree::List(vec![Tree::Null, Tree::Number(1.5)]),
        ),
    ]);
    Members::from([
        ("shade", Value::U32(2)),
        ("tier", Value::U32(7)),
        ("flags", Value::U32(9)),
        ("big", Value::U64(1 << 40)),
        ("delta", Value::I64(-12)),
        ("ratio", Value::F64(0.25)),
        ("label", Value::Text(Some(label.to_owned()))),
        (
            "tags",
            Value::Texts(vec![
                Some("first".to_owned()),
                None,
                Some("third".to_owned()),
            ]),
        ),
        ("bytes", Value::Bytes(vec![0, 7, 255])),
        ("origin", point("origin", 1, 2.5)),
        ("best", point("best", -3, 0.5)),
        (
            "points",
            Value::Array(vec![point("a", 4, 1.0), point("b", 5, 2.0)]),
        ),
        (
            "numbers",
            Value::Array(vec![Value::U32(10), Value::U32(20)]),
        ),
        ("held", Value::Tree(held)),
        ("extra", Value::Tree(Tree::Text("extra".to_owned()))),
        (
            "values",
            Value::Array(vec![
                Value::Tree(Tree::Number(3.0)),
                Value::Tree(Tree::Null),
            ]),
        ),
    ])
}

fn reflect(mirror: &BoundDefinition) -> String {
    let sent = sample("whole");
    let inputs = input("sample", Value::Struct(sent.clone()));
    let answered = match one(mirror.call("reflect", &inputs), "reflection") {
        Ok(Value::Struct(reflection)) => reflection.get("sample").cloned(),
        Ok(other) => return format!("reflected no struct: {other:?}"),
        Err(why) => return format!("reflected nothing: {why}"),
    };
    let Some(Value::Struct(answered)) = answered else {
        return format!("reflected no sample: {answered:?}");
    };
    let differing: Vec<&str> = sent
        .iter()
        .filter(|(name, value)| answered.get(name) != Some(value))
        .map(|(name, _)| name)
        .collect();
    if differing.is_empty() && answered.len() == sent.len() {
        "reflected every member".to_owned()
    } else {
        format!("reflected {differing:?} otherwise: {answered:?}")
    }
}

fn refuse(mirror: &BoundDefinition) -> String {
    let inputs = input("sample", Value::Struct(sample("refuse")));
    format!(
        "reflecting {}",
        shown(one(mirror.call("reflect", &inputs), "reflection"))
    )
}

fn lost(mirror: &BoundDefinition) -> String {
    match mirror.call(
        "find",
        &input("key", Value::Text(Some(LOST_KEY.to_owned()))),
    ) {
        Err(failed) if failed.is_outcome_unknown() => "finding ended unknown".to_owned(),
        other => format!("finding ended otherwise: {other:?}"),
    }
}

fn tree(mirror: &BoundDefinition) -> String {
    let inputs = input("sample", Value::Struct(sample("treed")));
    match one(mirror.call("tree", &inputs), "tree") {
        Ok(Value::Tree(tree)) => format!(
            "treed {}",
            tree.to_json().unwrap_or_else(|refused| refused.to_string())
        ),
        other => format!("treed {}", shown(other)),
    }
}

fn texts(mirror: &BoundDefinition) -> String {
    let found = one(
        mirror.call("find", &input("key", Value::Text(Some("alpha".to_owned())))),
        "found",
    );
    let missing = one(
        mirror.call("find", &input("key", Value::Text(Some("beta".to_owned())))),
        "found",
    );
    let measured = one(
        mirror.call("measure", &input("bytes", Value::Bytes(vec![1, 2, 250]))),
        "sum",
    );
    let held = Tree::List(vec![Tree::Record(vec![("a".to_owned(), Tree::Null)])]);
    let weighed = one(
        mirror.call("weigh", &input("value", Value::Tree(held))),
        "nodes",
    );
    format!(
        "found {}, missing {}, measured {}, weighed {}",
        shown(found),
        shown(missing),
        shown(measured),
        shown(weighed)
    )
}

fn node(label: &str, next: Option<Value>, content: Vec<Value>) -> Value {
    let mut members = Members::from([
        ("label", Value::Text(Some(label.to_owned()))),
        ("depth", Value::U32(99)),
    ]);
    if let Some(next) = next {
        members.insert("next", next);
    }
    if !content.is_empty() {
        members.insert("content", Value::Array(content));
    }
    Value::Struct(members)
}

fn depths(value: &Value, line: &mut String) {
    let Value::Struct(members) = value else {
        return;
    };
    if let (Some(Value::Text(Some(label))), Some(Value::U32(depth))) =
        (members.get("label"), members.get("depth"))
    {
        line.push_str(&format!(" {label}@{depth}"));
    }
    if let Some(Value::Array(content)) = members.get("content") {
        content.iter().for_each(|inner| depths(inner, line));
    }
    if let Some(next) = members.get("next") {
        depths(next, line);
    }
}

fn outline(mirror: &BoundDefinition) -> String {
    let inner = node("inner", None, Vec::new());
    let root = node("root", Some(node("after", None, Vec::new())), vec![inner]);
    match one(mirror.call("outline", &input("node", root)), "copy") {
        Ok(Value::Struct(copy)) => {
            let mut line = "outlined".to_owned();
            if let Some(root) = copy.get("root") {
                depths(root, &mut line);
            }
            line
        }
        other => format!("outlined {}", shown(other)),
    }
}

fn walk(walker: &BoundDefinition) -> String {
    let opened = walker.call(
        "open",
        &Inputs::from([
            ("label".to_owned(), Value::Text(Some("walk".to_owned()))),
            ("start".to_owned(), Value::U64(40)),
        ]),
    );
    let cursor = match one(opened, "cursor") {
        Ok(Value::Handle(cursor)) => cursor,
        other => return format!("opened {}", shown(other)),
    };
    let start = one(
        walker.call("use", &input("cursor", Value::Handle(cursor.clone()))),
        "start",
    );
    let visit = Value::Struct(Members::from([
        ("cursor", Value::Handle(cursor.clone())),
        ("skip", Value::U64(2)),
        ("steps", Value::Array(vec![Value::U64(1), Value::U64(2)])),
    ]));
    let position = one(walker.call("visit", &input("visit", visit)), "position");
    let waited = one(
        walker.call("wait", &input("ticks", Value::U64(3))),
        "waited",
    );
    cursor.release();
    format!(
        "walked from {} to {}, waited {}",
        shown(start),
        shown(position),
        shown(waited)
    )
}

/// Borrows the walker's counter and adds through it, as a C caller of the definition it answered.
fn lend(walker: &BoundDefinition) -> String {
    let loan = match one(walker.call("lend", &Inputs::new()), "loan") {
        Ok(Value::Struct(loan)) => loan,
        other => return format!("lent {}", shown(other)),
    };
    let Some(Value::Definition(counter)) = loan.get("counter").cloned() else {
        return format!("lent no counter: {loan:?}");
    };
    let added = one(
        counter.call("add", &input("amount", Value::U64(5))),
        "total",
    );
    let refused = one(
        counter.call("add", &input("amount", Value::U64(13))),
        "total",
    );
    format!(
        "lent a counter adding to {}, {}",
        shown(added),
        shown(refused)
    )
}

/// Subscribes a listener made here, then releases the subscription, saying what the listener heard meanwhile.
fn listen(subscriptions: &BoundDefinition) -> String {
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let hearing = heard.clone();
    let listener = match subscriptions.hand_in(
        "subscribe",
        "heard",
        HandedOperations::new().with("hear", move |inputs| {
            hearing
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(shown(inputs.get("value").cloned().ok_or_else(String::new)));
            Ok(())
        }),
    ) {
        Ok(listener) => listener,
        Err(refused) => return format!("no listener: {refused}"),
    };
    let subscribed = subscriptions.call(
        "subscribe",
        &input("heard", Value::Handed(listener.clone())),
    );
    let subscription = match one(subscribed, "answered") {
        Ok(Value::Handle(subscription)) => subscription,
        other => return format!("subscribed {}", shown(other)),
    };
    subscription.release();
    drop(listener);
    let heard = heard
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    format!("heard {} until released", heard.join(" "))
}

/// Makes the mirror step `step` through the first mirror, walker or subscriptions `context` reaches, answering the line
/// it writes; `None` for a step that is no mirror step.
pub fn mirror_step(context: &Context, step: &BTreeMap<String, Json>) -> Option<String> {
    let kind = step.get("mirror").and_then(Json::as_text)?;
    if matches!(kind, "walk" | "lend") {
        return Some(match reached(context, WALKING_ID) {
            Some(walker) if kind == "walk" => walk(&walker),
            Some(walker) => lend(&walker),
            None => "walker absent".to_owned(),
        });
    }
    if kind == "listen" {
        return Some(match reached(context, SUBSCRIPTIONS_ID) {
            Some(subscriptions) => listen(&subscriptions),
            None => "subscriptions absent".to_owned(),
        });
    }
    let Some(mirror) = reached(context, MIRRORING_ID) else {
        return Some("mirror absent".to_owned());
    };
    Some(match kind {
        "scalars" => scalars(&mirror),
        "texts" => texts(&mirror),
        "reflect" => reflect(&mirror),
        "refuse" => refuse(&mirror),
        "lost" => lost(&mirror),
        "tree" => tree(&mirror),
        "outline" => outline(&mirror),
        other => format!("no mirror step {other}"),
    })
}
