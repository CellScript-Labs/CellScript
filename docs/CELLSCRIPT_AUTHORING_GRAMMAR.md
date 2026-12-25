# CellScript Authoring Grammar

## Status and scope

Edition 2027 uses one business-language vocabulary: `resource`, `action`,
`lock`, `require`, ordinary expressions and control flow, and structured
lifecycle relations. A Type group artifact binds one or more named `action`
declarations to that group. An explicit Lock-group artifact selects an ordinary
`lock` declaration.

The syntax remains an evolving alpha contract. This document describes its
bounded executable surface, not a CellScript 1.0 grammar freeze or production
acceptance. Issue [#98](https://github.com/CellScript-Labs/CellScript/issues/98)
tracks the authoring convergence. The [authoring target](CELLSCRIPT_AUTHORING_TARGET.md)
and [semantic foundation](CELLSCRIPT_SEMANTIC_FOUNDATION.md) define the broader
requirements and independent verification boundary.
The [syntax surface review](CELLSCRIPT_SYNTAX_SURFACE_REVIEW.md) tracks future
convergence proposals and completed contract fixes separately.

The earlier preview spelling is recorded in the immutable
[alpha.2 grammar snapshot](https://github.com/CellScript-Labs/CellScript/blob/f7a7a0f6458dec594f75bd0e2c8cd65fa914a1e2/docs/CELLSCRIPT_2027_PREVIEW_GRAMMAR.md).
It is historical source, not an alternate current grammar.

## Package selection

```toml
[package]
name = "example"
version = "0.1.0"
edition = "2027"
entry = "src/main.cell"
```

The source edition, compiler release, target, metadata schemas, and witness and
deployment ABIs have separate identities. A spelling change does not implicitly
change an entry payload or its `WitnessArgs.input_type` placement. See the
[current source contract](CELLSCRIPT_SOURCE_CONTRACT.md).

## Explicit source syntax: authoring-v17

The current source-semantics identity is
`cellscript-source-semantics-2027-0.33-authoring-v17`. There is one current
parser, with no legacy syntax switch. A source epoch is independent of the
Cargo release version and of deployed wire/hash domains.

Declare `has consume, burn` to authorize destruction. Choose
`destroy_singleton_type(token);` for absence of any output with that
Type hash. Use `destroy_unique` or `destroy_instance` for a particular
identity. A `burn_amount` quantity proof remains runtime-required.
The parser rejects `has destroy` and bare `destroy token;`.
The default compiler and both strict assurance profiles use this grammar.

Named declarations default to module-private. `pub` exports a name and
`pub(package)` restricts access to modules of the resolved package. Explicit
`private` is accepted and omitted by the formatter. Attributes precede
visibility. Named budgets, role catalogs and data shapes remain local.
A private action or lock may be selected as an artifact entry. Its executable
parameters and witness encoding remain available to the selected builder.
Only exported names appear in the package interface. Unqualified helper
parameters retain their private call labels.

`resource` is the only Cell declaration. After the optional capabilities,
write at most one `claim_to(T)`, followed by identity, default hash and capacity
policies. The compiler rejects `contention(shared)`. It records EffectFacts and
access templates for [transaction-level scheduling](CELLSCRIPT_SCHEDULER_HINTS.md).
The claim policy names a non-claimable
resource. A successful claim consumes its named operand once. Its result
type alone supplies no conservation or authorization guarantee.

```cellscript
pub resource Token has store { amount: u64, }
pub resource Voucher has store, consume claim_to(Token) { amount: u64, }
pub resource Pool has store, replace { reserve_a: u128, reserve_b: u128, }
pub action redeem(input voucher: Voucher) -> Token { claim voucher }
```

The shared kernel below applies inside ordinary and group-bound entries.
Newlines and comments are whitespace; they never terminate an operation.
Braces delimit executable scopes and structured lifecycle bodies. An ordinary
`require` checks one pure Boolean condition. A mapped guard may also
check a direct, hash-bound child invocation as described below.

```ebnf
module-header = "module", path, ";" ;
module        = module-header, error-decl*, item*, EOF ;
error-decl    = "error", identifier, "{", error-member, (",", error-member)*, ","?, "}" ;
error-member  = identifier, "=", "-"?, integer ;
failure-name  = identifier, "::", identifier ;
item          = attribute*, visibility?, declaration ;
visibility    = "pub" | "pub(package)" | "private" ;
attribute     = "#[type_id(", string, ")]"
              | "#[scheduler_hint(", hint-list, ")]" ;
body          = "{", statement*, tail-expression?, "}" ;
statement     = "let", "mut"?, binding-pattern, (":", type)?, "=", expression, ";"
              | "require", "let", variant-pattern, (":", type)?, "=", expression, ("else", failure-name)?, ";"
              | "return", expression?, ";"
              | ("break" | "continue"), identifier?, ";"
              | "require", expression, ((",", message) | ("else", failure-name))?, ";"
              | assignment, ";" | expression, ";" | block-statement ;
block-statement = if-statement | for-statement | while-statement
                | labelled-loop | borrow-scope | lifecycle-block ;
constructor   = "new", type-path, "{", field-initializers?, "}" ;
record-update = "new", type-path, "{", "..", expression, ",", field-initializers, "}" ;
generic-call  = callable, "::", "<", type-list, ">", "(", arguments?, ")" ;
labelled-call = identifier, "(", labelled-argument, (",", labelled-argument)*, ","?, ")" ;
labelled-argument = identifier, ":", expression ;
bool-block    = ("and" | "or"), "{", expression, ",", expression, (",", expression)*, ","?, "}" ;
type          = scalar-type | path | type-application | "()"
              | "(", type, ")" | "(", type, ",", type-list?, ")"
              | "[", type, ";", unsigned-bound, "]"
              | "&", "mut"?, type ;
list<T>       = (T, (",", T)*, ","?)? ;
unsigned-bound = unsigned-integer | constant-path ;
```

This kernel is read together with the domain productions and restrictions
below. In particular, not every syntactically valid expression has executable
support. Existing type, ownership, source-binding, bounded-layout and target
admission checks continue to apply.

`&mut T` is recognized syntax for a reserved type boundary, not an executable
general mutable-reference ABI. Ordinary read-only helper views and checked
borrow scopes retain their separate admitted contracts.

- `module`, `use` and `const` declarations end in `;`. Field, argument,
  generic-argument, tuple, array, import and named-limit lists use commas.
  Trailing commas and newlines are permitted. Header modifiers such as
  `identity(field(id))` remain explicitly delimited modifiers before a body.
- `value();` discards its result. An admitted final `value()` supplies a tail
  value. A tail is unique and final; callable return compatibility is checked.
  Loop bodies do not acquire an implicit callable return. `return;` returns no
  value. `return` followed across a newline by `value;` returns that value.
- A braced `if`/`else`, loop or borrow scope needs no extra statement
  semicolon. An `else` may begin on the following line. Existing final `if`
  branch-value rules remain checked in the enclosing value context.
- Separate all `match` arms with commas, including braced arms. The final
  comma is optional. Write each action `transition before -> after;` as its
  own statement.
- `(value)` and `(Type)` group; `(value,)` and `(Type,)` are singleton tuples;
  `()` is unit. Source type printing uses explicit singleton commas. Existing
  packed/commitment V0 type-spelling domains retain their established spelling;
  source rendering is a separate operation.
- `new pair<T> { value, }` constructs an ordinary admitted value. Lowercase,
  underscores, qualified names and resolved aliases do not select a different
  grammar. `new` grants neither Cell lifecycle permission nor allocation
  authority. Members such as `Vec::new()` remain ordinary callable paths.
- Generic calls use `::<...>`. The dedicated typed operations
  `read_ref::<Type>()`, `create_unique::<Type>(identity = ...) { ... }` and
  `replace_unique::<Type>(identity = ...) value { ... }` use that punctuation
  too, while retaining their existing authority/type restrictions. Type
  applications in type positions remain `Pair<Type>`.
  The unique operations also accept empty `()` identity arguments, deriving
  the requested policy from the resolved Cell declaration. A declaration with
  `identity(none)` cannot supply a unique policy; imports and aliases resolve
  their defining declaration before derivation. Explicit policies must match
  that declaration and retain the existing identity/capability checks.

### Structured forms and statement boundaries

Braces delimit a region; the surrounding production determines whether that
region is a statement or an expression. In an admitted expression position,
the final value and an explicitly discarded value remain different AST forms.

| Form in a callable body | Boundary and result |
| --- | --- |
| `let`, `return`, `break`, `continue`, assignment | Statement ending in `;`; a newline does not terminate it. |
| `consume cell;`, `destroy_singleton_type(cell);` | Explicit Unit disposal statement, with its own ownership and policy checks. |
| `require condition;`, `require condition, "message";` | Each statement checks one pure condition and ends in `;`. Separate statements retain separate evidence and failure locations. |
| `Pattern => { require condition, "message"; true },` | The arm block has an explicit Boolean tail. A block ending with a requirement statement yields Unit. |
| An admitted call, arithmetic expression, tuple, array or `new Type { ... }` | `;` discards the result. A final unterminated expression supplies the block's tail value, subject to return and ownership checks. |
| `create ... { ... }`, `create_unique::<T>(...) { ... }`, `replace_unique::<T>(...) cell { ... }` | These are structured expressions. Before another statement their result is discarded; a final unterminated occurrence can supply a tail value. An explicit `;` discards that value while retaining the operation's checks. |
| `replace before -> after { ... }`, `preserve after from before { ... }` | Unit checks with an implicit statement boundary at `}`. Neither supplies a returned Cell. Replacement requires all four envelope treatments; preservation only compares its selected fields. |
| `pool`, `retire`, `fresh` | Structured lifecycle statements, with no extra semicolon after `}`. Their internal named clauses keep their required semicolons and list commas. |
| `if`/`else`, `match`, ordinary block | The existing statement/expression context and branch type rules determine the result. A closing brace alone does not discard a value. |
| Loop, labelled loop, borrow scope | Statement scope, with no extra semicolon after `}` and no implicit callable tail return. |
| `audit`, type `validity` | Delimited declaration regions rather than returned values. Audit remains metadata-only; validity contains pure terminated predicates. |

For example, an anonymous `create` at the tail of `action mint(...) -> Token`
can provide its returned Cell. Adding `;` changes that body to discard the
expression result; the compiler must still check the callable's declared return.
A formatter never inserts that discard to normalize the appearance of braces.

### Declaration and domain coverage

| Family | Syntax boundary and admission |
| --- | --- |
| Imports and constants | `use path::{name, ...};`, optional aliases; `const NAME: Type = expression;` |
| Value records and enums | `struct`/`enum`, optional bounded type parameters and value abilities; comma-separated fields/variants; existing public fixed-layout admission |
| Cell-backed types | Concrete `resource` with optional capabilities, `claim_to(T)` and explicit identity, hash and capacity policies |
| Ordinary callables | `fn`, `action`, `lock`; comma-separated ports and parameters; optional argument labels derived from private function parameters; retained source qualifiers, return/output signatures and action transition clauses |
| State transitions | Existing state-path/state-name forms; transition clauses and flow edges end in `;`; initial/terminal state lists retain their explicit terminators |
| Invariants and validity | An aggregate requires an enclosing `scope`. Bare targets inherit it and explicit views must agree with it. Predicate/count/assertion clauses end in `;`. `forall binding in view<T>` derives its role from the finite view |
| Collections | `collections`, named allocation limits and typed Vec/OrderedMap/OrderedSet members; comma-separated entries and unchanged finite bounds |
| Nested codecs | `data_shape`, typed element and distinct named limits; no implicit witness budget or source authority |
| Typed Cell data reads | `cell.data.field` and `cell.data.rows[index].field` for fixed schemas. A row array contains fixed, serializable value records with unsigned scalar, hash, address, or fixed-byte fields |
| Named Cell roles | `cell_roles`, named finite scan/selection/byte limits and explicit role policies; comma-separated policy entries; no inferred authority |
| Ordinary lifecycle | Existing `consume`, destruction policies, claim/settle, create/read operations and bounded `consume_each`/`create_each`; executable restrictions remain explicit |
| Successors and preservation | `replace` has all four mandatory treatments; `preserve after from before { fields, }` is an explicit field whitelist, without implicit disposition |
| Group-bound policies | Type group artifacts select `action` declarations; Lock group artifacts select `lock` declarations. Fixed roles and `pool`, `retire`, `fresh` use the selected context. Policy clauses end in `;` and lists use commas |
| Audit | `audit name { expected_evidence = external_policy(value); }`; metadata-only evidence, never an executable accepting condition |
| Patterns and control | Name/tuple/wildcard and immutable record bindings, `require let` variant checks, match patterns and expression/block arms, short-circuit Boolean lists, labelled break/continue, if/for/while and statement-scoped borrow/reborrow |

### Labelled helper calls

```cell
fn difference(received: u128, spent: u128) -> u128 {
    received - spent
}
```

Both `difference(total_in, total_out)` and
`difference(received: total_in, spent: total_out)` are valid. A labelled call
uses every parameter name in declaration order. Type checking resolves the
callee before checking its labels. The rule covers private generic functions
and explicitly qualified calls within the defining module. External generic calls may resolve a qualified path without a separate import. Each expression
is evaluated once, left to right, in the usual call slots. Public and package
functions, entry declarations, builtins and indirect calls use positional
arguments. Remove the former `#[named_args]` attribute when migrating a
private helper.

### Record bindings, variant checks and updates

`let PoolBalances { reserve_a, reserve_b: quote, total_lp: _ } = balances;`
evaluates `balances` once and projects the named fields. Name every declared
field once. Use `_` to discard a field, or `field: local` to rename it. The
pattern must match every value of the resolved record type and bind owned,
non-linear values. For an owned, non-linear fixed-layout record, a final
`..` explicitly omits the remaining fields. It follows at least one named
field and must omit at least one declared field. For example,
`let PoolBalances { reserve_a, reserve_b: quote, .. } = balances;` still
evaluates `balances` once. A `match` arm can use the same record-rest pattern.
`require let` remains a single enum variant check.

An `if` expression can select between two owned fixed-layout values of
the same record type. Read the selected record's fields after the join.

```cell
let selected = if prefer_first { first_quote } else { second_quote };
return selected.amount >= selected.minimum;
```

`require let SwapResult::Accepted(amounts) = quote(...);` evaluates the
right-hand side once. It rejects with `assertion-failed` on a different enum
tag and binds the payload in the enclosing scope on success. Each payload
slot uses a name or `_`. Use `match` when cases need distinct control flow.
An optional `else SwapError::Rejected` before the semicolon assigns a
protocol error to a tag mismatch. A failure in `quote(...)` keeps its
original exit code. See [input header reads](CELLSCRIPT_BYTE_ACCESS.md#reading-a-dao-rate-once).

```cell
let expected = new PoolBalances {
    ..before,
    reserve_a: before.reserve_a + amount_in,
    reserve_b: before.reserve_b - amount_out,
};
require after == expected;
```

The update evaluates the base once, copies the unspecified fields, then
evaluates the overrides in source order. Admit an owned non-linear fixed-layout
record. A validated fixed `cell.data` view can supply the base when the
explicit value record declares the same field names and types as its schema.
The spread comes first and names at least one override. Record equality checks
each admitted field value. In a direct `require` equality, each copied field
has a checked ProofPlan obligation tied to its guard. Cell Lock, Type Script,
capacity and lifecycle remain explicit.

Each `flow` edge is a clause ending in `;`, including the final edge before
`}`. Commas separate names in initial/terminal state lists; a comma cannot
replace an edge's semicolon. Comments and newlines do not terminate an edge.

An optional `require condition, "message"` keeps its message across comments
and newlines, including a direct `match` arm. The arm's following separator is
separate from the message comma; formatting cannot detach the failure message.

Entry-source qualifiers use the canonical prefix form, such as
`witness value: T`, `protected cell: T` and `lock_args owner: Address`.
Every action and Lock parameter declares its source explicitly; `read name: T`
is the read-only CellDep source. A markerless entry parameter receives E1032
after resolved typing, ownership and ABI checks, with the corresponding prefix
spelling. Ordinary helper parameters remain unqualified arguments. A leading
`mut` on an admitted witness value makes its local binding mutable, as in
`mut witness count: u64`; it grants no write authority over transaction data.
Cell references, protected/Lock-args ports and bounded owner/view parameters
retain their independent immutability restrictions.
Postfix `value: witness T`, `cell: protected T` and `owner: lock_args Address`
receive E1032 with the prefix spelling. The source words remain ordinary nominal
type names in type positions, including qualified paths and type applications.
Actions, Locks and helpers share this parameter parser. Named Cell outputs use
inline `output name: Type` ports and the Unit entry convention. The removed
`-> name: Type` and `-> (first: Type, second: Type)` signatures receive E1032.
Ordinary `-> T` value returns, including anonymous returned Cells and tuple
values, remain distinct from named Cell roles. Declaring an output port binds
a proposed Cell; executable lifecycle policies establish its business guarantees.
The selected artifact supplies coordinates and coverage independently of this
spelling. See the [action tutorial](wiki/Tutorial-09-Action-Model-and-Canonical-Syntax.md).

### Delimited validity predicates

Type validity uses an explicit region inside the type body:

```cellscript
resource PositiveAmount has store {
    amount: u64,
    validity {
        require amount > 0;
    }
}
```

The region contains at least one pure `require` predicate, each ending in `;`.
Only one validity region is admitted per type; ordinary fields may appear
before or after it. A field named `validity: T` remains an ordinary field,
including with intervening whitespace. Predicate purity, approved environment
reads, helper dependencies and runtime evidence retain their existing checks.
The old unbraced section receives E1032 with the required braced spelling.
Braces do not turn metadata-only or deferred predicates into executable proof.

### Collection storage and bounds

`Vec<T>` does not select one backing model by itself. A supported fixed-width
local vector created by `Vec::new()` has 256 bytes of stack backing and capacity
`256 / element_width`. Encoded Cell fields are views, arena
members follow their named `collections` policy, and bounded Cell selections
and output plans retain separate source and codec contracts. Native
`cellc explain collections --json` report v2 and editor hover show the actual
resolved model, widths and bounds. Declaration reserve/growth scenarios remain
separate from actual storage and do not prove program paths or resource fit.
See the [collections support matrix](CELLSCRIPT_COLLECTIONS_SUPPORT_MATRIX.md#authoring-guidance).

### Numeric patterns and transaction loans

An integer literal in a `match` arm is checked against the scrutinee's
integer type. Dispatch evaluates the scrutinee once and checks arms in source
order. Whole-value duplicates, including duplicates in alternatives, are
errors. A numeric match requires a final irrefutable arm. For example,
`match mode { 0 | 1 => 10, 2 => 20, _ => 30, }` has a fallback even for a
narrow source. An `i32` scrutinee also admits a minus sign followed by one
integer literal, including `-2147483648`. The negative spelling requires
`i32` even for `-0`. Zero and negative zero count as one pattern for
coverage. A preceding irrefutable alternative makes subsequent alternatives
unreachable. General expressions are excluded. For example, a signed
status can use `match code { -7 | -2 => 1, 0 => 2, _ => 3, }`.

An observation-only helper may borrow `InputView<T>` or `OutputView<T>`
as a direct immutable parameter. An exported helper uses a concrete,
exported resource schema. The qualified declaration survives imports and
aliases. The caller supplies the actual coordinate. For raw byte readers,
`source::input_view(i)`, `source::output_view(i)`, `source::group_input_view(i)`
and `source::group_output_view(i)` produce a `SourceView`. These loans carry no
authentication. A plain integer cannot supply source evidence. The checker
follows constructor evidence through each reached helper call.

For an index `i: u64`, choose a coordinate before reading. For example,
`ckb::cell_type_u8(source::input(i), 0)` reads transaction input `i`.
`source::group_input(i)` selects input `i` within the current group.
The corresponding output constructors are `source::output(i)` and
`source::group_output(i)`. A private helper can forward a selector through
a `u64` parameter when every reached call supplies an unmodified selector.
Apply index arithmetic before selecting the owner. A bare index or
arithmetic on the selector itself loses source evidence and triggers E1016.
For an exported `SourceView` parameter, supply a view such as
`source::input_view(i)` at the call site.

The [checked byte helpers](CELLSCRIPT_BYTE_ACCESS.md#fallible-source-reads) distinguish
complete Script args, raw byte comparisons, optional WitnessArgs fields and
bounded word reads. A caller can match the status before reading a value.
The first executed failed guard determines the mapped error. A fatal VM
read during expression evaluation keeps its original failure code.
For an input creation header, [`ckb::input_has_header(input)`](CELLSCRIPT_BYTE_ACCESS.md#detecting-a-missing-input-header)
exposes absence as a boolean before reading a field.

### Fixed byte construction

Byte string literals support the same indexing as named fixed arrays.
For example, `b"das"[2]` selects the byte `115`. When a helper receives
a byte literal, a dynamic index still checks the actual array length.

To compare a little-endian word against a readable tag, give the helper
one fixed byte parameter and widen each byte before combining the terms.

```cellscript
private fn word(bytes: [u8; 4]) -> u64 {
    return bytes[0] as u64 + (bytes[1] as u64) * 256 +
           (bytes[2] as u64) * 65536 + (bytes[3] as u64) * 16777216;
}
```

With inlining and constant folding enabled, `word(b"appl")` gives
`0x6c707061` at compile time. This optimization requires a complete
literal of the declared length and a fully evaluable `u64` expression.
If an index is out of range, an operation exceeds that width or a divisor
is zero, the compiler leaves the evaluation to the ordinary lowering path.

Use `bytes::concat(raw, b"\x00\x00\x00\x80")` to append four bytes to a
fixed byte array. A 32-byte `raw` gives exactly `[u8; 36]`. Convert a digest
explicitly with `digest.0`. Each of two or more operands must have type
`[u8; N]`. Empty pieces contribute zero bytes. The checked sum may not
exceed 256 bytes. Operands are evaluated once from left to right and the
result owns a copy of the bytes. There is no length prefix, padding, endian
conversion or hashing. For variable-length content, use a bounded
`Vec<u8>` and append fixed pieces with `extend_from_slice`.

For [packed transaction transcripts](CELLSCRIPT_SIGNING_TRANSCRIPT.md#authoring-ranges),
pass `[(offset, length), ...]` as one argument, followed by the message
prefix and suffix. The personalized call takes a final domain of up to
16 bytes. Ranges are evaluated in source order. Only the personalized
call also accepts an inline list of triples. Each third item must be
a string literal, either `"raw"`, `"u32-le"` or `"u64-le"`. Use the same tuple
arity for the entire list. The last two forms put the little-endian
byte length immediately before that read, including a zero-length read.

### Packed witness fields

The [joint acceptance cases](../tests/support/finance_batch_wire.rs) for
#149, #150 and #155 use ordinary v17 calls. They target two existing
encodings and leave the deployed readers in place. Runtime and cost
acceptance of these cases is pending.

The controls use the Ordered and Multi SDK encoders, the existing
[`read_batch_operation`](../examples/finance/concentrated-batch/src/lib.cell)
and a field-by-field wire reader. The first comparison includes the
business conversion. The second isolates the cost of decoding. The VM
observer checks each syscall result, reported remaining length, and
copied bytes against the transaction witness. It checks the offset,
status and returned value of every logical word, including cache hits,
against the bytes already loaded. At retained helper boundaries it also
compares the returned record in VM memory with the SDK row or its
[explicitly widened business value](reports/0.40/BATCH_WIRE.md#returned-bytes).
The [field controls](reports/0.40/BATCH_WIRE.md#first-failure) also
compare the executed failure site and its declared identity at every
Ordered and Multi field boundary.
Additional cases put a short Lock
field before a long sibling and use different absolute and group inputs
to check the owner and coordinate across helper calls.

```cellscript
struct BatchOperationWire has fixed, serializable {
    kind: u64,
    owner: u64,
    selector: u64,
    recipient: u64,
    amount: u64,
    bound: u64,
    price_limit: u128,
    closing_tick: u64,
    steps: u64,
    gross: u64,
    payout: u64,
}

struct MultiBatchOperationWire has fixed, serializable {
    operation: BatchOperationWire,
    pool: u64,
}

const ORDERED_BYTES: u64 = encoded_size::<BatchOperationWire>();
const MULTI_BYTES: u64 = encoded_size::<MultiBatchOperationWire>();
```

The packed width is the checked sum of field encodings in declaration
order. No alignment or host padding is added. Ordered Batch occupies
96 bytes. Multi Batch appends an eight-byte pool index at offset 96.
Amounts and bounds stay unsigned 64-bit values on the wire.

```cellscript
let tape = source::input(proof_index);
let amount = witness::view_at::<MultiBatchOperationWire>(tape, offset).operation.amount;
let widened = amount as u128;
```

`view_at` requires an immediate field path. It emits only the selected
field's logical reads. The example reads eight bytes at offset + 32.
It does not require the pool index to be present. Selecting the nested
`operation` alone reads its 96 bytes. A view cannot be stored or passed
as a value. The original source or bounded Witness owner determines
the coordinate and bounds. A runtime cache may fetch additional bytes
without requiring them to be present.

For a literal base the compiler can combine the base and each field
displacement into one exact reader argument when their sum fits in
`u64`. Other sums retain the ordinary checked addition at the point
of the corresponding read.

An immediately widened `u8`, `u16` or `u32` projection such as
`witness::view_at::<Header>(tape, base).count as u64` can use the
zero-extended reader result directly. This applies only to the selected
field. Materialized records keep their declared field types. Narrowing
a wide value or adding an intermediate cast retains the ordinary checks.

`witness::decode_at::<T>(tape, offset)` materializes all fields in
declaration order, starting at the supplied offset. It neither probes the
whole extent first nor rejects trailing bytes. A `u128` reads the low word
before the high word. The first failing read retains the ordinary witness
reader's error. Each argument is evaluated once, from left to right.

```cellscript
require wire::fits_at::<BatchOperationWire>(witness::size(tape), offset)
    else Decode::Short;
let operation = witness::decode_at::<BatchOperationWire>(tape, offset);
```

Use this explicit guard only where protocol order calls for a complete
length check. `fits_at` checks `size >= width && offset <= size - width`.
For a literal offset and a representable end the compiler can emit
just `size >= end`. Both forms evaluate the size argument once, even
when the requested range cannot fit.
It reads no bytes and cannot authenticate the supplied extent. Use the
size of the same raw witness or the same bounded field. A failing size
query retains its own error. A false predicate selects the caller's
declared error. Exact-length protocols must also reject a suffix.

When a protocol checks fields in sequence, apply the same field path
to the guard and to the read.

```cellscript
let size = witness::size(tape);
require wire::fits_at::<MultiBatchOperationWire>(size, offset).operation.amount
    else Decode::Short;
let amount = witness::view_at::<MultiBatchOperationWire>(tape, offset).operation.amount;
require amount > 0 else Decode::ZeroAmount;
require wire::fits_at::<MultiBatchOperationWire>(size, offset).pool
    else Decode::Short;
```

A projected guard returns a boolean. The compiler substitutes the end of
the selected field relative to the record start for the width. Here the
first guard needs 40 bytes from `offset`, the last needs 104. A zero
amount in a 40-byte prefix therefore reports `ZeroAmount` first. The
path `.operation` tests the 96-byte nested record. No guard reads any
field or adds an unchecked runtime offset to the base.

The initial record boundary accepts concrete local plain structs with
`fixed, serializable` and no identity or validity policy. Width calculation
also accepts fixed scalar encodings, arrays and tuples. The reader accepts
unsigned integers, `Hash`, `[u8; 32]` and nested records of these values.
Unsupported field decoders, recursive layouts, dynamic collections,
references and unresolved shapes fail at compilation. A layout has a
maximum depth of 32 and a budget of 1,024 expanded nodes. Widths must
fit the compiler's checked fixed extent. A size constant may depend on a
record containing arrays with named lengths. Array bounds resolve in
the record's declaring module, including private constants and imported
aliases. A cycle through an array length and its record size is rejected.

```cellscript
const PREFIX: u64 = encoded_size::<BatchOperationWire>();
struct Packet has fixed, serializable {
    bytes: [u8; PREFIX],
    pool: u64,
}
const PAIR_BYTES: u64 = 2 * encoded_size::<Packet>();
```

Here `PAIR_BYTES` is 208. The two records are laid out consecutively.
The compiler checks each intermediate extent before using it in arithmetic.

### Named unsigned bounds

Unsigned bounds accept integer literals, constant paths and parenthesized
expressions. Multiplication, division and remainder bind more tightly than
addition and subtraction. Each level associates left to right. A declared
constant checks all intermediates at its own unsigned width. A direct bound
uses checked u128 arithmetic before its destination limit is applied.
Division truncates toward zero. Overflow, underflow and zero divisors reject
the declaration, even when no expression uses the constant. A named
constant may use the builtin `encoded_size::<T>()`. Direct bounds exclude
calls. Shifts, ordinary function calls, casts, signed operands and cycles
are excluded. Write `const TAG: u8 = 7;`
to select the width at the declaration.
Names resolve in the defining module with normal alias and visibility rules.
The direct parser allows at most 64 terms. Resolution permits 32 reference
levels and 4,096 evaluation steps per bound, including the layout nodes
visited by size constants. For example, a field can use
`[u8; HEADER + 2 * PAYLOAD]`. Every codec, allocation and policy limit
still applies to the evaluated value.

```cellscript
const ITEMS: u32 = 3;
const ARENA_BYTES: u32 = 256;
const EVENTS: u32 = 3;

collections Work {
    limits { bytes: ARENA_BYTES, allocations: EVENTS },
    rows: Vec<u64> { items: ITEMS }
}

data_shape Messages {
    element: Vec<u8>,
    limits { items: ITEMS, payload_bytes: 8, encoded_bytes: 128 }
}
```

The same rule covers array lengths such as `[u8; ITEMS]`, the numeric limits
and count-interval endpoints in `cell_roles`, and the existing numeric argument
positions of `NestedValues`, `NestedBytesView`, `NestedRecordView`,
`BoundedCellSet`, `BoundedList` and `WitnessBytesView`. Those constructors retain
their distinct admission, ownership, source and codec contracts. Ordinary
nominal/generic applications continue to take type arguments.

The `maximum_bytes` argument of `witness::bounded_raw`, `witness::bounded_lock`,
`witness::bounded_entry` and `witness::bounded_output_type` also accepts a
`u64` module constant. It follows the same constant-reference rules within
the inclusive range `0..=65536`. The active lexical binding for a named bound
must be a module constant. An annotation such as `WitnessBytesView<output_type,
LIMIT>` must resolve to the same owner and bound as the constructor.

Named bounds normalize to the existing literal type/policy nodes before layout,
specialization and artifact admission. They introduce no new encoded format or
V0 hash spelling. Formatting preserves the authored constant names and comments;
native explanation reports resolved numeric bounds. A literal replacement with
the same value retains the established executable/layout contract.

`witness::type_policy_args_blake2b(view, tag)` accepts a bounded entry witness
view of at most 4,076 bytes. The tag can be a u32-range integer literal or a
`u64` module constant. The result is a `Hash` over the positional payload
selected by the complete Type Script hash at the view's Cell coordinate.
The reader checks that record's tag and the canonical policy envelope before
returning the digest. [Policy payload reads](CELLSCRIPT_POLICY_WITNESS_ABI.md#reading-a-peer-type-policy-payload)

### Scoped aggregates and executable evidence

`assert_conserved(Type.field)` is the intent form of a matching input/output
sum equality in the same resolved numeric domain. Bare targets inherit the
invariant scope; explicit views must agree with it. Keep declared `reads` and
scope: they identify the invariant's domain and coverage, rather than merely
listing calls found elsewhere in the module.

```cellscript
resource Coin has store { units: u128, }
invariant supply {
    trigger: type_group;
    scope: group;
    reads: group_inputs<Coin>.units, group_outputs<Coin>.units;
    assert_conserved(Coin.units);
}
action verify() {
    xudt::require_group_amount_conserved();
}
```

The established raw group helper checks complete Cell data encoded as exactly
one little-endian u128 at offset zero. Its API name does not require the source
field to be named `amount`. A u64 beside eight unrelated bytes, a shifted u128,
or a larger/dynamic record is a different field domain and cannot acquire
checked conservation evidence from that helper. Explicit `pool` relations keep
their separate resolved field-sum guards and admitted numeric domains.

Native ProofPlan evidence also requires helper coverage on every accepting path
of the selected entry, through actual calls or an emitted unconditional prelude.
An unused helper, another action, a conditional call or an early return cannot
supply missing coverage. Tagged artifacts require every selected variant to be
covered. The common-check callable retains its existing independent scalar/Unit
admission; this rule does not admit arbitrary group helpers into that contract.
An aggregate delta's rendered argument is not a typed binding to a helper
operand, so finding a minted/burned helper alone leaves that delta
runtime-required. Native ProofPlan analysis does not introduce an independent
checker proof for arbitrary source aggregates.

The explicitly selected `fungible-type-group-v1` compiler profile uses an
eligible invariant as a structural domain template and implements a different,
conditional contract: authorized owners may issue/destroy, while non-owners
must conserve checked u128 totals in nonempty input/output groups. Its
`selected-profile-invariant` and `selected-profile-aggregate` records state
owner-or-conservation explicitly; they do not label the source equality
unconditionally checked. Ordinary source names cannot select that profile.
See the [target-profile tutorial](wiki/Tutorial-05-CKB-Target-Profiles.md#fiber-is-an-interoperability-path-not-a-target-profile).

`require` checks a pure Boolean condition at runtime. `audit` records metadata claims. Neither an audit name nor an
unlowered invariant is runtime authorization evidence.

### Operators and literals

From weakest to strongest: assignment (`=`, `+=`, right-associated), range
(`..`, non-associative), `||`, `&&`, equality (`==`, `!=`), ordering
(`<`, `<=`, `>`, `>=`), bitwise `|`, `^`, `&`, shifts, addition/subtraction,
multiplication/division/remainder, casts, prefix operators, and postfix
call/index/field access. Casts associate left and prefix operators associate
right. `&&` stops at the first false operand and `||` stops at the first
true operand. Binary operators evaluate left to right and evaluate each
reached operand once.

Projected assignment into a mutable local fixed array accepts a runtime
index of type `u8`, `u16`, `u32` or `u64`. The assignment evaluates its
right-hand side, then each selector once. An out-of-bounds runtime index
fails with `bounds-check-failed`. Other elements and earlier value copies
retain their original contents. The same rule applies to a fixed array
inside a local record or tuple.

The parser limits the combined depth of nested casts, calls, indexing, and
field access to 64 wrappers per expression path. Sibling arguments and
elements have independent paths through that limit.

Records that hold other records by value form a reference graph, and records
are counted by declaration: an alias, a qualified spelling or a reference
through another module neither lengthens nor shortens a chain. A chain of
distinct records may be at most 64 deep, one record may have at most 8192
downward reference paths, and one module may declare at most 25000 reference
steps in total. Later phases follow these references again from every
signature and call site that names a record; those walks share a budget of
2000000 steps per module compile. A graph beyond a limit is rejected before
the first walk, with one diagnostic that names the record and the limit.
Every bundled example stays far below these limits.

The `and { a, b, }` and `or { a, b, }` blocks use the same rule over two
or more comma-separated terms. Pure Boolean combinations are valid in
`require` and type validity predicates. Use separate requirement statements
when each condition needs its own failure location or checked evidence.

Bitwise operators bind more tightly than comparisons: `mask & 1 != 0` means
`(mask & 1) != 0`. Unparenthesized comparison chains, including mixed equality
and ordering, reject; write `a < b && b < c`, or explicitly group a boolean
comparison. `<<`, `>>` and other multi-character operators require contiguous
source characters; comments cannot join separate operator tokens. Nested
closing type arguments are parsed in type context.

A decimal literal preceded by unary minus can take an explicitly expected
`i32` type. This covers typed constants and initializers, function arguments
and returns with an `i32` signature, and explicit casts such as
`(-4096) as i32`. The signed range includes `-2147483648`. A literal below
that bound is a source diagnostic.

An explicit unsigned narrowing cast checks the full source value against
the target range. This includes `u128` to `u8`, `u16`, `u32`, `u64`, and
`usize` (64 bits in the CKB profile). An explicit cast between `i32` and
one of those unsigned types or `u128` also checks that the value fits the
destination. For example, `offset as u64` requires a nonnegative `i32`
offset, and `index as i32` requires an unsigned index at most
`2147483647`. An out-of-range value exits with runtime error 20
(`numeric-or-discriminant-invalid`). `isize` is reserved: the CKB profile
has no variable-width signed integer, so a source that names it is
rejected; use `i32` or `u64`.

Decimal integers and `0x` hexadecimal integers admit single underscores only
between digits and must fit unsigned 128-bit source values. Malformed suffixes,
separators, hex digits and overflow reject as a complete offending literal.
Family-specific bounds still apply to arrays, budgets and bounded codecs.
No integer suffixes or arbitrary constant-expression generics are introduced.

Text uses double quotes and UTF-8. Admitted ASCII escapes are `\n`, `\r`,
`\t`, `\0`, `\\`, `\"` and `\'`; `\u{...}` has one to six hexadecimal digits
and must denote a Unicode scalar. Raw control characters and line breaks,
surrogates, out-of-range scalars and malformed escapes reject. Byte strings
use `b"..."`, ASCII text/escapes and exact `\xNN`; Unicode escapes and non-byte
content reject. Single-quoted string aliases were removed. Identifiers use
Unicode 17.0.0 XID_Start or `_`, then XID_Continue, pinned by
`unicode-ident = "=1.0.24"`, without normalization or case folding. Editor
UTF-16 positions remain distinct from source byte offsets.

### Attribute and permission rules

Attributes precede visibility and the declaration. `type_id` is meaningful only
on admitted concrete resources and value records; generic
value records cannot acquire Cell identity through that attribute.
`scheduler_hint` is action-only. Unknown attributes, repeated attributes,
repeated values and conflicting parallel/sequential hints reject. Every
accepted attribute has a consumer. The removed `#[capability(...)]` form has no
alias; lifecycle permissions use `has ...`. Cell capabilities and value
abilities retain their separate semantic domains.

### Source tooling

The public formatter layouts the lossless source document from the same parser.
It preserves exact comment text and token order, grouping, scopes and explicit
discard/tail distinctions. It reparses candidates, compares exhaustive semantic
AST structure and checks idempotence before allowing a write. AST display
rendering is separate from rewriting an existing file.

Line width is a soft boundary: comments and literal contents are not rewritten
to satisfy it. Layout accepts indent widths 0..16, line widths 1..4096 and
0..16 blank lines between items; formatted output has a four-source-budget
cap. Rejection leaves the source intact. CLI package formatting prepares all
candidates before per-file atomic replacements, checks for stale sources and
reports an already-written prefix on an I/O failure. A package replacement is
not a filesystem transaction. LSP formatting uses the captured document and
workspace revision; stale results are rejected by session ownership.

## Counter proof witnesses

In a package with a declared counter verifier policy, an action can take
`witness proof: ZkProof<Policy>` as its sole parameter and call
`zk::require_valid(proof);` as its first statement. The policy identifier
resolves from the package deployment declaration. See the
[proof profiles and entry witness ABI](CELLSCRIPT_ZK_PROFILE.md#package-bound-counter-witness).

## Ordinary successor relations

A relation states its complete data, Lock, Type Script, and capacity treatments:

```cellscript
replace before -> after {
    data = same except {
        owner = recipient,
    };
    lock = exact_hash(recipient_lock_hash);
    type_script = same;
    capacity = same;
}
```

`type_script = same` checks the complete Type Script hash. It does not establish
business-object identity, a unique instance, or preservation of an `id` field.
Those are separate field or declared identity obligations. `capacity = same`
checks exact capacity equality. All four treatments are required; omission
never means that the compiler supplies a policy default.

`lock = same` preserves the complete Lock Script hash. `lock = exact(address)`
accepts an `Address`; `lock = exact_hash(script_hash)` requires the dedicated
`ScriptHash` domain. Typed Cell views expose `cell.lock_hash` and
`cell.type_hash` as `ScriptHash`. The `ckb::cell_lock_hash` and
`ckb::cell_type_hash` functions accept raw selectors from `source::*`.
`ckb::script_hash(hash)` explicitly admits a trusted raw `Hash` into that domain;
this conversion does not establish deployment, authorization, or Script
existence.

Use `data = same;` to preserve every field. For an exhaustive policy, write
one treatment per field:

```cellscript
data {
    collection_id = same,
    token_id = same,
    amount = same,
    owner = recipient,
};
```

```cellscript
data = same except {
    owner = recipient,
};
```

Use `data = same except { ... };` for a partial update with at least one
assignment. Whole-data preservation and partial updates expand against the
concrete schema. Unknown,
duplicate, or incompatible assignments reject. A schema upgrade that changes
this expansion needs exact old/new review evidence; see
[schema acknowledgements](CELLSCRIPT_SCHEMA_ACKNOWLEDGEMENTS.md).

A `replace` relates one predecessor to one successor. That local cardinality
is inherent in the construct. It does not prove that the whole current Script
group has only one input or output.
The complete relation establishes its own lineage; authors need not repeat
`transition before -> after;` for the same pair. A field-qualified transition
such as `transition before.state: Live -> after.state: Filled;` remains a
separate declared-flow check. Likewise `preserve after from before { owner, }`
only compares the selected fields: it establishes neither ownership disposal
nor data completeness, Lock, Type Script or capacity preservation.
The declared flow graph still constrains state changes. A field-qualified
transition selects a particular edge; an edge bound with `by action_name`
requires that action to declare the exact transition. The remaining named-output
fields keep their independent verification requirements.

For a single consumed resource and a single successor of that type, a
`u64` field may use a checked decrease. A direct `require` must compare the
same values with `>` or `>=`. The success edge must be the only path to the
subtraction block. The amount can be an immutable witness. The same proof
also admits `before.used + (before.limit - before.used)` for the successor's
`used` field when the checked difference uses those same two predecessor
fields. Retain the computed difference if other instructions need it. This
proves a field update, with the ordinary output-field and Lock checks. A
payment of the difference to a separate output needs its own evidence.

## Explicit Type Script group

```cellscript
module cellscript::examples::semantic_foundation_2027;

resource Token has store, replace, relock {
    owner: Address,
    amount: u64,
}

action transfer(
    input token: Token,
    witness recipient: Address,
    output next: Token,
) {
    require token.amount > 0;

    replace token -> next {
        data {
            owner = same,
            amount = same,
        };
        type_script = same;
        lock = exact(recipient);
        capacity = same;
    }
}
```

The runnable package is
[`examples/semantic-foundation-2027`](../examples/semantic-foundation-2027/README.md).
The package selects that action and its Type group context in `Cell.toml`:

```toml
[[artifacts]]
name = "token-transfer"
context = { kind = "type-group" }
bindings = "group-relative"
coverage = "fixed-group"
layout = "Token"
dispatch = "single-entry"
entry = "transfer"
```

`single-entry` selects one action and uses the ordinary entry witness ABI.
A package with one matching single-entry declaration can use the default
build. `--artifact token-transfer` selects it explicitly. A package with
multiple matching declarations selects one by name. To share a deployed
Type Script across several operations, name the actions and their numeric
tags in a [`policy-witness-v1` artifact](CELLSCRIPT_POLICY_WITNESS_ABI.md).

The artifact states its execution context, role bindings, coverage, layout,
and dispatch separately. Transaction Cell input roles use parameter
declaration order. Witnesses and CellDeps use their own coordinate systems.
Inline output roles use declaration order. The selected artifact supplies
the action's physical coordinate system. Ordinary builds use
transaction-absolute binding.
`cellc expand --artifact <name>` shows the resolved roles and obligations.
VS Code hover uses the active artifact. Set `cellscript.entryArtifact` and
reload the window to select among multiple artifacts in one package.

`consume binding;` ends ownership of one named linear Cell binding. It
contributes Unit to the enclosing block and is admitted only as a statement.
Use `replace` for a checked successor, `pool` for pooled accounting,
`fresh` for a new output, and `retire` for an explicit absence policy. A plain
`consume` spends an input. Every successful path must continue its type
into an output or use the input to construct or constrain an output field
of another type. This conversion requires `burn`. For retirement without
a successor, use an explicit absence proof (`destroy_singleton_type` or
`retire`) in place of `consume`.
`burn` alone does not answer for a consumed value, and an absence proof
contradicts a path that declares, returns or creates an output of the same
type. See [linear ownership](CELLSCRIPT_LINEAR_OWNERSHIP.md).
See the [action tutorial](wiki/Tutorial-09-Action-Model-and-Canonical-Syntax.md)
for worked examples.

| Context | Bindings | Coverage | Layout | Supported dispatch |
| --- | --- | --- | --- | --- |
| Type group | `group-relative` | `fixed-group` | One named Cell-backed schema | `single-entry`, `policy-witness-v1` |
| Type group | `transaction-absolute` | `action-defined` | Layouts used by the action | `single-entry`, `policy-witness-v1` |
| Lock group | `group-relative` | `authorization-only` | No Type-group layout | `single-entry` |
| Lock and Type | `transaction-absolute` | `action-defined` | None | `single-entry` |

Fixed coverage checks the complete current Type group. The compiler derives
the exact input and output counts from the resolved roles and rejects extra
group members. Structured lifecycle roles must be accounted for once on every
accepting path. Conditional relations account for their own execution paths.

A fixed-group action can also check foreign funding and settlement Cells
through typed transaction views. A `ckb::input::<Funding>(index)` binding
observes a transaction input. Use a Script hash check when the foreign Cell
must have a particular identity. `ckb::cell_dep_data::<State>(index)` uses
the resolved CellDep index and an exact fixed Cell schema of 1–512 bytes.
The resulting `CellDepDataView<State>` supports local aliases and
field reads. Fixed Input, Output and CellDep views can read a directly
embedded named record when its fields satisfy the same packed layout
rules as a fixed record array element. The record is copied into an owned
value and the complete Cell must match the declared extent. Use
`ckb::cell_dep(index)` for the dependency's Script
identity or creation header. Another Script can verify the same funding Cell in the same
transaction. [CKB Script group execution](https://docs.nervos.org/docs/tech-explanation/script-group-exe)

A transaction-wide status action can serve both roles when the package
explicitly declares the [shared entry contract](CELLSCRIPT_PROTOCOL_BUNDLE.md#one-status-entry-for-lock-and-type-groups).
The compiler checks the selected action and its inferred effects. The source
spelling of ordinary actions and Boolean Locks stays the same.

An action-defined artifact keeps coverage in the body. For example, a
hand-written `action verify()` can scan the current group, read distinct
schemas, and use absolute transaction positions alongside those reads.

```toml
[[artifacts]]
name = "asset"
context = { kind = "type-group" }
bindings = "transaction-absolute"
coverage = "action-defined"
dispatch = "single-entry"
entry = "verify"
```

Use `policy-witness-v1` and an `actions` table to give each action-defined
operation its own numeric tag and witness parameters. Each selected body
continues to check its complete transaction obligations. The artifact omits
`layout` because each action owns its transaction coordinates and coverage.

## Failure ABI

The native compiler advertises `failure_abi = "cellscript-failure-abi-v1"` in
its language contract. Declare module-local errors after the module header
and before other items. The declaration gives each identity one nonzero
signed byte in -128 through -1 or 1 through 127. The compiler rejects
unknown references, duplicate names and duplicate business codes.
Runtime identities live in a separate namespace. An exit byte alone can
be ambiguous when a protocol reuses a runtime code.

```cell
module payments;

error PaymentError {
    BelowMinimum = 7,
    MissingLimit = -128,
}

fn payable(amount: u64, limit: u64) -> bool {
    require limit != 0 else PaymentError::MissingLimit;
    return amount >= limit;
}

lock unlock(witness amount: u64, lock_args limit: u64) {
    require payable(amount, limit) else PaymentError::BelowMinimum;
    true
}
```

An explicit mapping applies when a condition evaluates to false or a
`require let` pattern has a different tag from the evaluated value.
A rejection in a called helper terminates the current process. Arithmetic,
bounds and load failures during evaluation retain their own semantics.
The first executed failure wins. Short-circuited operands do no work.
Ordinary guard messages and explicit error mappings are mutually exclusive.
An unannotated requirement retains its assertion failure. A Lock still
authorizes through its Boolean return value.

For a direct `require ckb::trusted_spawn_wait_cell_dep_hex4(...) else E::Denied;`,
the compiler requires the existing exact manifest and dependency bindings.
Only a successful WAIT reporting a nonzero child status uses the mapping.
Transport errors retain status 1. The child mapping must be distinct from
1 and 0. The emitted transport is shared, so all status-only SPAWN/WAIT calls in
an artifact must use one mapping if any does. One mapped site is allowed
per callable. EXEC has no remappable child status. The checker validates
the parent control flow within this boundary. Child cryptography remains
an external assumption.

The selected artifact records used assignments in
`typed_semantics.failure_abi`. Each typed failure retains its source
identity and signed exit. Machine records store the corresponding byte.
The checker reconstructs the assignment set from typed failure sites,
checks the terminal exits, validates mapped transport branches and checks
the associated ProofPlan records. EffectFacts retain the context,
lifecycle and process dimensions. This evidence does not establish
whole-program equivalence or recover errors hidden in a Boolean helper.

### Interpreting an observed Script exit

For the selected artifact, Rust provides
`runtime_errors::failure_candidates_for_exit(&metadata, exit)`. The
generated TypeScript builder publishes `builderManifest.failure_abi`
and `protocolFailureCatalog`. Call `failureCandidatesForExit(exit)` with
the signed byte reported for the Script. TypeScript rejects values outside
the signed byte range, including unsigned encodings such as 255 for -1.
Do not pass a node rejection, a transport error or a missing exit as a
Script status.

Zero returns `None` in Rust and `null` in TypeScript. For other statuses
the result contains the signed `exit` and two independent optional fields.
`protocol` gives the module, declaration, variant and exit assigned by the
artifact. `runtime` gives the matching entry in its runtime catalog.
Both fields can be absent. Both can also be present, for example when
a business rule uses exit 1 and a reader can fail with `SyscallFailed`.
Catalog membership alone cannot prove the origin of a rejection. Use
the executed instruction and the checked lowering record for that.

The generated `explainCellScriptRuntimeError` returns `null` for a code
assigned by the protocol, even when the message resembles a runtime
diagnostic. `runtimeErrorInfoByCode` remains a direct runtime catalog
lookup for callers that already know the origin.

The native editor and the browser language service show the qualified
variant and signed exit on a declaration or mapped guard. For a byte
also used by the runtime, hover names the corresponding runtime code.
Go to Definition selects the variant in that error declaration. While
typing `else PaymentError::`, completion uses the active document's
declarations even if the guard is unfinished. These hints describe
source declarations. The generated SDK catalog contains assignments
retained by the selected artifact.

## Explicit Lock Script group

```cellscript
module cellscript::examples::lock_script_2027;

resource Vault has store {
    owner: Address,
}

lock unlock(
    protected vault: Vault,
    lock_args owner: Address,
    witness claimed_owner: Address,
) {
    require vault.owner == owner;
    require claimed_owner == owner;
    true
}
```

The runnable syntax fixture is
[`examples/lock-script-2027`](../examples/lock-script-2027/README.md).
Its manifest selects the Lock entry explicitly:

```toml
[[artifacts]]
name = "vault-lock"
context = { kind = "lock-group" }
bindings = "group-relative"
coverage = "authorization-only"
dispatch = "single-entry"
entry = "unlock"
```

Helpers and other selectable entries may follow the Lock declaration. The
bounded explicit Lock artifact admits zero or one protected Cell view and
retains read-only CellDep ports. It does not introduce tagged Lock dispatch
or claim fixed Type-group input/output coverage. The removed `lock_script`
declaration receives E1032; names such as `fn lock_script` and the separately
defined `ckb::lock_script` API remain contextual ordinary names.

These public-value equalities demonstrate source binding, not authenticated
ownership. A real ownership Lock needs a proof bound to the transaction and
owner credential. Its `AuthorizationOnly` semantic disposition records the
Lock responsibility separately from data, successor, identity, and capacity
responsibilities belonging to a Type Script or another explicit policy.

## Other fixed-role relations

Type Script entries support bounded pooling, retirement, fresh creation and
metadata-only audits directly in the action body. Named policy clauses may
appear in any order. Executable `pool`, `retire`, `fresh` and `replace` policies
use shared statement syntax and compose in checked action branches. Every
accepting path must account for each affected role exactly once. Missing or
overlapping dispositions and repeated lifecycle operations in loops reject.
These policies require declared action roles; they are not helper declarations.
When a structured policy and an ordinary `consume` or named `create` account
for the same role on different branches, each keeps its actual executable
instruction binding. A conditional lower-level output check by itself does
not require that output check to execute on every accepting path.
Existing field-constraint completeness checks still apply to the other paths.
An inferred fixed-group kernel successor with an explicit destination Lock
retains its actual consume/create sites and builder-set capacity policy. It
does not acquire the capacity equality required by complete `replace`.
`audit` remains an entry-level metadata declaration and never supplies an
executable branch condition.

Named data fields in `fresh` and `pool` may appear in any order, with every
schema field present exactly once. The resolved schema owns encoded field
offsets. Fresh initializers and each output's pool initializers retain authored
field order; pool sum guards precede output initialization. Local, imported and
aliased schemas use the same resolved initializer checks. Reordering a source
list is therefore not a formatter normalization or a promise of identical ELF
bytes.

```cellscript
pool value_flow {
    inputs { left, right, };
    outputs { merged, };
    data {
        owner { merged = recipient, },
        amount = conserve,
    };
    lock { merged = exact(recipient), };
}
```

A pool names non-empty, unique local input and output sets. At least one
unsigned numeric field uses `conserve`, which generates an overflow-checked
`u128` sum-equality over the named roles. Other fields and each output Lock
have exact assignments in declared output order. The operation checks Type
Script group membership only when the resolved roles belong to the current
Type group. Ordinary transaction-absolute roles do not acquire Type Script
equality from the nominal Cell schema. Pooling uses quantity accounting and
leaves capacity planning to the transaction builder.

```cellscript
retire expired {
    absence = field(note_id);
}

fresh next {
    data {
        note_id = next_id,
        owner = recipient,
        amount = 0,
    };
    identity = field(note_id);
    lock = exact(recipient);
}
```

Retirement requires an exact `field(...)`, `ckb_type_id`, or `singleton_type`
absence policy. Fresh creation initializes all fields, names its output role,
and constrains the destination Lock. Its identity clause is optional: omission
derives the resolved Cell declaration's policy, including the non-unique `none`
policy. An explicit clause must match that declaration; `identity = none` cannot
disable a declared unique identity. Fresh identity
policies are `none`, `ckb_type_id`, `script_args`, `singleton_type`, or
`field(name)`. Retirement has no successor data, Lock, Type Script or capacity
relation. Fresh creation uses the output role's resolved physical binding:
fixed group coverage selects a `group-output` coordinate, while ordinary or
action-defined transaction-absolute bindings select an `output` coordinate.
The nominal Cell schema alone does not select a Script group. Capacity planning
remains with the builder under the applicable declaration/profile checks.
`retire` and `fresh` each name one role. A `pool` derives its input and output
counts from its role lists.

Native `cellc expand` and Cell-role/entry hover share a resolved policy view.
For data, identity/accounting, Lock, Type Script, capacity and cardinality it
shows `explicit`, `derived-and-enforced`, `unconstrained-by-this-relation`, or
`not-applicable`. An explicit policy can originate in the Cell declaration or
the operation contract, including an omitted identity request resolved from
that declaration. The separate evidence label remains authoritative: an
explicit policy with `builder-evidence-required` is not a runtime proof.
The view also shows actual role selectors, selected entry, coverage and fixed
group counts. Local relation cardinality does not establish full group coverage.
Retirement identifies its actual group-output or transaction-output scan,
filtered by the input Type Script hash. A declared capacity floor is displayed
separately from predecessor/successor equality; the floor keeps its own verifier
obligations. Hover bounds long details and points to the complete expansion.
The browser summary omits these native policy records and directs users to
native expansion rather than reconstructing evidence from a type name.

For example, a type declaring `identity(field(id))` can use
`fresh next { data { id = new_id, }; lock = exact(owner); }` or
`create_unique::<Note>() { id: new_id, } with_lock(owner)`. Its identity policy
is resolved before kernel elaboration and appears as `field:id` in semantic
expansion. No Lock, capacity or Type ID builder contract is inferred merely
because the source omitted the identity request. In particular, CKB TYPE_ID
creation keeps its separate declared Type ID and builder-plan requirements.
The shared [declaration-derived identity fixture](../tests/syntax_combo/authoring/declared-identity.cell)
also exercises replacement and explicit conflict rejection has its own corpus
fixture. Retirement's absence policy remains mandatory and independent.

The advanced `replace_unique::<Note>(identity = field(id)) before { id: before.id, }`
form retains its declared identity-continuity policy and anonymous output
semantics. It has a different envelope from complete `replace`; Lock and capacity
equality are not supplied by that syntax. `claim voucher` and `settle before`
are prefix expressions that can provide admitted tail values. Claims
retain their declared resource result type. Settlement retains its
applicable state/output obligations. Both operations require a named Cell
operand. In expressions such as `(claim)` or `settle + 1`, the names refer
to ordinary values. The lifecycle operations' input and result coordinates and
remaining evidence boundaries are shown by `cellc expand`. See the shared
[unique/retire](../tests/syntax_combo/authoring/branch-unique-retire.cell),
[receipt](../tests/syntax_combo/authoring/receipt-claim-kernel.cell) and
[settlement](../tests/syntax_combo/authoring/settle-kernel.cell) fixtures.
Claims without a declared resource result are rejected at the source site.

The lower-level `burn_amount(cell, field = amount)` requests quantity
destruction, independently of object retirement. Its quantity-delta verifier
remains runtime-required. Metadata does not claim output absence for it;
strict executable admission rejects the unsupported path, and permissive
fail-closed artifacts abort with `quantity-burn-runtime-required` (89).
Use `retire` only when an exact object-absence policy is the intended rule.

```cellscript
audit settlement_policy {
    expected_evidence = external_policy(recipient);
}
```

An audit subject must be pure, type-correct, and cannot capture a Cell-backed
linear value directly. Audit evidence has no executable condition or accepting
branch. It never replaces a `require`, authorization proof, or migration.

## Group entry grammar

Expressions, types and ordinary statements use the shared parser.

```ebnf
group-action = "action", identifier, "(", list<type-port>, ")",
               "{", type-statement*, "}" ;
type-port    = ("input" | "output"), identifier, ":", cell-type | witness-port ;
lock-entry   = "lock", identifier, "(", list<lock-port>, ")",
               "{", lock-statement*, tail-expression?, "}" ;
lock-port    = "protected", identifier, ":", cell-type
             | "lock_args", identifier, ":", type
             | "read", identifier, ":", cell-type | witness-port ;
witness-port = "witness", identifier, ":", type ;
```

An artifact can select actions anywhere in its entry module. A fixed Type
group action needs at least one Cell role and uses the unit status convention.
A selected Lock returns a boolean by definition and may be placed anywhere
in its source module. Its explicit artifact admits at most one protected Cell view.

| Role | Resolved source |
| --- | --- |
| `input`, `output` | Input or output in the selected role coordinate system |
| `protected` | Lock group input zero |
| `lock_args` | Current Lock Script arguments |
| `read name: T` | Read-only CellDep view, without group membership authority. The role supplies the borrow. |
| `witness` | `WitnessArgs.input_type` at the first group input, with the existing output fallback |

Expansion and entry metadata retain these physical bindings and declared
witness order. The [multi-action policy contract](CELLSCRIPT_POLICY_WITNESS_ABI.md)
selects its entry points separately.

### Edition 2027 source spelling changes

| Before | Current spelling |
| --- | --- |
| `type_script transfer(input token: Token, output next: Token)` | `action transfer(input token: Token, output next: Token)` |
| The declaration keyword selected the Type group and coverage | The artifact declares `context`, `bindings`, `coverage`, and `layout` |
| A Type Script declaration was the module's only entry | A module declares several actions and the artifact selects its exports |

The group entry keeps its callable name, role order, and witness encoding and
placement across these spelling changes.

## Structured lowering and evidence

The parser retains declaration spelling and spans for formatting and source
maps. It generates structured AST/IR and semantic records directly; printed
expansion is never generated and reparsed as a second source language.
`cellc expand` displays the resolved obligations, roles, fields, source bindings,
conditions, and metadata-only claims for inspection. Successor execution records
bind each field and destination Lock to actual typed Create operands. Human
output includes the referenced local-definition DAG; JSON keeps structured
operands and CFG locations. Display text is not a substitute for those checked
value bindings or proof of arbitrary business semantics.

The checker independently verifies the bounded typed, CFG, ABI, machine, and
semantic-foundation contracts. Source and source-map identities remain separate
from semantic identities. The execution context, physical Cell role contract,
and witness dispatch contribute to the entry-contract identity. For a fixed
group, the checker binds the declared layout and role count to the typed record
and checks the exact cardinality guards in the ELF.

Current closure needs agreement across native parsing and diagnostics,
formatting, type and flow checks, lowering, metadata and the independent
checker, CLI, manifest-aware LSP, browser metadata/language services, editor
snippets, runnable examples, syntax-combination seeds, and VM positive and
negative cases. Neither metadata compilation alone nor a formatter round-trip
establishes on-chain behavior or production acceptance.
