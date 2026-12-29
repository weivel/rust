# Described definitions

How the `host` module binds a definition service from what its library's text says of it, so a Rust plugin calls a
library that ships no Rust source: the load, the bound object, the values it takes and answers, handles, carried
definitions, enums and which thread a call runs on. What a description is, and the check that holds it, are the
standard's `docs/descriptions.md`. The code is in [src/host/description/](source/src/host/description/README.md). When
the binary closes and how a holder lets go is the same for a bound definition as for any other, in [host.md](host.md).

## The load

- **The reader is the caller's.** The host never loads the standard, so a library's text is read by the
  `ContractsReader` its caller hands it in `HostOptions`, as `standard::StandardContractsReader` provides it. The host
  asks it in the order the core's `docs/contract/host.md` gives: the text is read, compared with the declaration, and
  each definition the library answered compared with what the text says of it, before anything is bound. The contracts
  read are kept for as long as the library's binary is open, which every bound definition that can still be called
  holds, so nothing a caller lets go of leaves one without its description. The kinds each role takes, the shape of a
  refusal and a release, and where the context lies are the reader's rules, which the binding does not repeat.
- **The layout is the platform's.** The description is then read once into Rust values, and every struct it names is
  laid out by this platform's C rules from its members in order, a definition's operations among its members by
  offset: every member's offset and size, and every struct's size, must be what the description states, or the load is
  refused as the caller's mistake naming the member. So is a kind above the last the binding knows, an element a
  pointer or an array cannot hold, an operation that takes no context first, a
  description listing a `weivel_status` that is not `core.h`'s, a name in the description that is not UTF-8, and a
  definition whose struct ends before its first shape.
- **Plans are built at the load.** Each operation's steps, its answer and refusal blocks, its function, the
  definition's context and every release are made once; a call looks up only its operation by name. The call itself
  is the standard's (`weivel/calls.h`): the description's calls are prepared through libffi at its first call, and
  each operation is invoked with one pointer per parameter, so no count of parameters or floating-point arguments
  limits what Rust calls beyond libffi's own. They are held among the holdings the unload of the binary the description
  lies in releases while it is still mapped, since freeing them reads the description; a call through a definition
  kept past that unload answers that the binary was unloaded. The described
  definition is registered awaiting releases as its `BoundDefinition`, whose `address` is the very address its
  definition's function answered, which is also the address it crosses the plugin seam as.

## Calls and values

`BoundDefinition::call(operation, inputs)` takes `Inputs`, a map keyed by input parameter name, over one `Value` enum:
`U32` (an enum's value included), `U64`, `I64`, `F64`, `Size`, `Text` (none for NULL), `Texts`, `Bytes`, `Array`,
`Struct` (`Members`, a struct's members by name in the order they were put, an answer's in the description's
order, its names shared with the description rather than copied), `Tree` (the standard's value tree), `Handle`, `Definition`, `Unbound` and `Handed`. A
pointer is what it points at, a counted array, texts or bytes carry their own count, which the binding writes, and a
left-out input or member is its kind's zero: 0, NULL, an empty array or a value of kind NONE. A leading `size`, every
count, the context, storage and a DESCRIPTION member, which the definition described beside it carries, are the
binding's: naming one, a name the operation or struct does not take, a value of
another kind than its parameter's, a text holding a NUL, a number in a value tree that is not finite, a key twice in a
record, or structs nested deeper than `WEIVEL_STANDARD_VALUE_DEPTH_LIMIT` is the caller's mistake, and nothing is
called. Every input is written into memory of the call's own, which lives until the call answers: cut, with the
answer and refusal blocks, from an arena the call's thread keeps and empties again, so a call allocates only what its
answer is made of. Where a wrong value lies is spelled out only when it is wrong. `tests/allocations` pins how many
allocations a `reflect` and a `negate` make, so a call that grows slower by allocating fails a test.

`Tree::to_json` writes a value tree as compact JSON for any caller that hands one on as text: each record's members in
the order it holds them, a number in the shortest form that reads back as itself, and a text with its quote, backslash
and control characters escaped. A number that is not finite has no JSON form and answers `NonFiniteNumber`, the first
one met; the conformance suite writes each vector's files through it.

A call answers `Ok(DescribedAnswer::Answered(answers))` on OK, each answer by name, a NULL pointer, a NULL handle, a
NULL definition and a value of kind NONE left out, `Answers::value` reading an operation's one answer; and
`Ok(DescribedAnswer::None)` on NONE. Anything else is a `DescribedCallError` carrying the `operation`, its `status` as
a `CallStatus`, and `detail` and `fix`: `Returned` with the provider's own `weivel_status`, its refusal's texts for
REFUSED, and `is_outcome_unknown` for a call that may have been carried out, since it left for another program and no
usable answer came back; `CallersMistake` for what was refused before anything was called, an operation the definition has none of or
its provider does not offer (its pointer past the `size` the definition answered, or NULL there) included;
`Unloaded` once the library's binary has closed; and `ProviderFault` for an answer the binding cannot read, as one
nesting deeper than the limit, a record holding a key twice or a text that is not UTF-8, which is never replaced; the
answer is released all the same. A struct lies one level below the one holding it by value or reaching it through a
pointer or an array, and both walks keep their own stack rather than recursing, so the limit is reached on any
thread's stack. Every answer and the
refusal are released, once their values are copied out, through the release the description names for each, but an
answer carrying a definition; an answer naming no release, as a text the provider keeps, is released by no one.

## Handles and carried definitions

- **A handle is a value whose drop releases it once.** A HANDLE answer, or a HANDLE member of an answer, is a
  `DescribedHandle`, freed through the release its description names by `DescribedHandle::release`, by the drop of its
  last clone, or by its library's unload, which releases every handle still held while the binary is still mapped; any
  later release does nothing. Handed back as an input it must be live, of the same library and of the type the input
  takes, and the call uses it until it returns: a release meanwhile, from another thread or by the unload, marks it
  released at once and frees it only once the last call using it has returned.
- **A definition an answer carries is bound too.** A DEFINITION answer or member is a `BoundDefinition`, bound from the
  description nested in its carrier's, whose layouts and plans were built at the load. It lives, with every handle and
  answer got through it, as long as the answer that carried it: `Answers::release` ends that answer, so every later
  call through the definition is the caller's mistake, and once the calls running in it have returned, whatever was
  got through it is released, then the answer through the release its description names. The drop of the answer and
  of every clone of the definitions it carried ends it too, and so does the library's unload.
- **A definition described beside its description is bound only when read.** A DESCRIBED_DEFINITION member is an
  `UnboundDefinition`, its DESCRIPTION member, the one its `type` names, carried with it and never a member of its own.
  Nothing of it is checked or bound while the answer holding it is read, so a definition reaching itself through such
  members never recurses: `UnboundDefinition::bind` has the host's
  `ContractsReader::check_description` pass the description, the standard's `weivel_standard_description_check`, and
  only then binds the definition through it. It lives, as everything bound of it
  does, as long as the answer that carried it. What stands in the way is an `UnboundRefusal`, told apart: no
  description beside it, the answer that carried it ended, the check's refusal, or a description the check passed that
  this binding cannot bind.
- **A definition handed in is made in Rust.** A DEFINITION input is a `HandedDefinition`, which
  `BoundDefinition::hand_in(operation, input, operations)` lays out by the description nested for the input's type: its
  `size`, its context the handed definition itself, and each operation of `HandedOperations` a closure over the
  operation's inputs by name, reached through a closure the standard makes from the description (`weivel/closures.h`),
  since Rust makes no function at run time, so no count of operations, inputs or doubles limits it beyond libffi's own.
  An operation it leaves out is NULL. A handed operation reads inputs only, each as a served call's input is read; one
  taking an answer or a refusal, or a definition the standard's closures cannot make (where the system forbids
  executable memory), is the caller's mistake at `hand_in`. It answers OK, the status its closure gives instead, or
  OUTCOME_UNKNOWN for one that panicked, since it may have done part of its work. The operation borrows the struct for
  the call and its provider copies what it keeps, so the caller keeps the handed definition, or a clone, until whatever
  the provider answered for it is released; a call already running holds the context alive past a release it makes
  itself. Handed where its input takes another struct, or anywhere but as an input, it is the caller's mistake.
- **Methods may stand for a definition.** `BoundDefinition::serve_nested(type_name, methods)` lays out the definition
  its description nests as `type_name` in C by the standard's closures, each operation, releases among them, handing
  the call, laid out as the wire engine hands a HOST_NATIVE provider one, to the method of its name: a record of its
  inputs by name in, a record of its answers by name, nothing or null for NONE, or a failure for
  REFUSED or OUTCOME_UNKNOWN out, exactly as a `Methods` provider across is served. One the standard's closures cannot
  make is the caller's mistake.
  `HandedDefinition::bound` binds a handed definition as a C caller sees it.
- **A value tree holds definitions.** `Tree::Definition` is a `TreeDefinition`: `Bound`, a definition a method was
  handed, bound by the description its contract nests so it is called as any other; `Handed`, one made in Rust; or
  `Methods`, laid out by the description of whatever takes it. A `Methods` takes and answers the node in process as
  across: a served call binds a definition handed in, and writes one answered as its own C struct, kept with the
  answer it lies in. Two nodes are equal only when they are the same definition, and none has a JSON form or a place
  in `value.h`'s tree.
- **An answer with no release is kept once per distinct value.** When a `Methods` provider is served across, an
  answer whose operation names no release, as a text the provider keeps, is written once and kept for as long as the
  export is served, every equal answer handed the same copy. A provider answering a new value with no release on every
  call so grows memory for as long as it is served: give such an answer a release.
- **A counted pointer answered NULL beside a count is a fault.** An ARRAY, TEXTS or BYTES member of an answer that is
  NULL while the member counting it is above zero refuses the answer, released as any answer whose read failed; NULL
  beside a count of zero is empty.
- **Binary lifetime.** A holding outlives the unload, so a bound definition stays callable while its holder holds it,
  and answers `Unloaded` once the binary has closed; each call holds the binary mapped until it returns. The unload
  shuts the library's holdings as it releases them, so a handle or a carried definition that a call still running
  answers afterwards is released as it is answered.

## Enums and blocking

- **Enums by name.** `BoundDefinition::enums` answers the `DescribedEnums` of its description, each enum by the name its
  header spells holding its entries' numbers by name, with `weivel_status` beside them as `core.h` spells it. A plugin
  reads them through its context, `Context::enums_of(object)`, which answers none for an object no description bound,
  and the same enums for a definition reached across the plugin seam, which the plugin's side binds again from the
  description the host hands beside it, and `Context::require_enums(enums, names, of)` answers exactly
  the enums and entries it names, the caller's mistake naming the first one the description lacks, so a name it does
  not carry stops its reader rather than reading as missing in every comparison.
- **Blocking is reported, not acted on.** `BoundDefinition::blocking_operations` names the operations the description
  marks `blocking`, in the struct's order. Every operation runs on the calling thread, those included, as Java's do: a
  Rust caller that must not wait is async and hands such a call to its own runtime's blocking pool.

## Binding with no library

`BoundDefinition::bind(definition, description)` binds a definition its caller got some other way, as a library's is
bound. It is `unsafe`, since the caller promises both pointers outlive the bound definition and that the standard's
check passed the description; no library stands behind it, so nothing is released at an unload, and every handle and
carried definition lives until its own release or drop.

## The hand layouts

The binding declares every struct of `description.h` and `value.h` by hand, and the standard's
`weivel_standard_refusal` beside them; `standard::declarations::standard_struct_layouts` lists each one's fields as
this compiler lays them out, and the layout test holds them to what the standard's `layouts` program prints. Each call
is made through a function pointer typed at the call from its parameters' kinds, every integer and pointer in a 64-bit
word and a `double` as itself, so the binding refuses to bind on a platform whose pointers are not 64 bits.
