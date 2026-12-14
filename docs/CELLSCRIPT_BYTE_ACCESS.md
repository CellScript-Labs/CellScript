# Byte reads and digests

Raw byte reads and cryptographic digests have distinct source contracts. Exact
32-byte reads return `[u8; 32]`; digest operations return their declared hash
domain. Equal widths do not permit implicit conversion between these types.
The [source contract](CELLSCRIPT_SOURCE_CONTRACT.md) owns the current artifact
and interface versions.

## Choosing an operation

| Interface | Meaning and bounds |
| --- | --- |
| `ckb::cell_data_hash_field(view)`, typed `.data_hash` | Consensus DATA_HASH; empty Cell data produces zero32 and has no 512-byte read-buffer limit |
| `ckb::cell_data_blake2b_span(view, offset, length)` | BLAKE2b of the complete specified range; checks `offset <= total` and `length <= total - offset`, and streams blocks of at most 128 bytes |
| `ckb::cell_data_bytes32(view, offset)` | Exactly 32 raw bytes; requires at least 32 remaining bytes and permits a longer suffix |
| ScriptRef `.args32`, `ckb::cell_*_args32(view)` | Raw Script arguments; requires exactly 32 argument bytes |
| `witness::bytes32(view, offset)` | Raw bytes from the complete requested 32-byte slice |
| `witness::lock_exact32`, `input_type_exact32`, `output_type_exact32` | The complete selected field must contain exactly 32 payload bytes; other fields may be larger |
| `witness::bounded_raw`, `bounded_lock`, `bounded_entry`, `bounded_output_type` | A complete read-only byte view with an explicit maximum, source and full length |
| `ckb::input_out_point_index`, `input_out_point_tx_hash_low` | An index or low hash word from an exact 36-byte OutPoint; a failed read cannot publish its scalar value |
| `dao::try_input_accumulated_rate(input)` | One creation header read returning `Option<u64>`. Only `ITEM_MISSING` yields `None`. |
| `ckb::input_has_header(input)` | Whether the input's creation header is available through the transaction header dependencies. Only `ITEM_MISSING` yields `false`. |
| `ckb::cell_lock_hash_low`, `cell_type_hash_low` | The low word of a Script hash; missing Type Scripts and failed reads reject |

Consensus DATA_HASH and BLAKE2b of Cell data are different operations. An empty
BLAKE2b span produces BLAKE2b(empty), rather than zero32. A requested raw range
is checked in full. Exact-field reads reject a wrong payload length instead of
truncating it or padding missing bytes.

`Hash::from_bytes(bytes)` explicitly interprets a 32-byte array as an ordinary
Hash. It does not compute a digest, establish existence or grant authority.
Serialize a real digest with its explicit `.0` payload when comparing it with
raw bytes. Exact/prefix/suffix Script requirements compare explicit bytes.

Low-word getters omit the remaining hash bytes and cannot establish complete
identity. Source coordinates identify where a read occurs; the application
still checks identity and authority. HeaderDep is not a Cell-data source.

For [packed witness records](CELLSCRIPT_AUTHORING_GRAMMAR.md#packed-witness-fields), use the
same field path on `wire::fits_at::<T>(size, base)` and
`witness::view_at::<T>(view, base)` to map a short field before its
exact read. A later field can be checked after earlier business rules.
Use `witness::decode_at::<T>(view, base)` for an ordered full decode.
The [Batch acceptance cases](reports/0.40/BATCH_WIRE.md) distinguish
field reads, nested record reads and full decodes on short inputs.

Editor completion and hover on a direct packed member show the field's
encoded type, byte offset and width relative to the record base. For
example, the Multi operation's `amount` starts at 32 and spans eight
bytes. Its `fits_at` guard needs 40 bytes from the base and returns a
boolean. Its `view_at` projection reads eight bytes. Selecting the same
field after `decode_at` still decodes all 104 bytes. These are layout
hints. Go to Definition follows the nested declaration, even when a
local variable has the same name. The caller supplies the witness
coordinate and base at runtime.

### Encoding fixed witness records in the SDK

Use `fixedStructContracts` from the generated TypeScript package to
select a supported ordinary struct. Pass exactly one record. The SDK
rejects a short input or a suffix. Nested fields retain their encoded
bytes, so the calling code chooses when to unpack the inner record.

```typescript
const row = sdk.decodeFixedStructData("MultiBatchOperationWire", bytes);
const operation = sdk.decodeFixedStructData("BatchOperationWire", row.operation);
const packed = sdk.encodeFixedStructData("MultiBatchOperationWire", {
  pool: row.pool,
  operation: sdk.encodeFixedStructData("BatchOperationWire", operation),
});
```

Here `row.operation` is 96 bytes and `row.pool` is eight bytes. Both
`operation.amount` and `operation.bound` are eight-byte little-endian
fields. The business conversion widens them separately. The Rust
[`decode_fixed_struct_data` and `encode_fixed_struct_data`](../src/fixed_cell_builder.rs)
functions take the artifact metadata first. Rust returns borrowed field
slices. The generated TypeScript decoder copies each field.

The encoder requires all declared fields exactly once and emits them in
declaration order. The SDK supports the [fixed field layouts](CELLSCRIPT_BOUNDED_RUNTIME_FOUNDATIONS.md)
published for the selected artifact. The Cell data catalog is separate.
These codecs check physical layout only. The application still selects
the correct witness, validates its enclosing format and checks authority.

### Reading a field from a longer tape in the SDK

Resolve the field path once for the selected artifact. Supply the
bounded payload and the record's starting byte on each read. A field may
be complete in a short record. For Multi Batch, the first 40 bytes
already contain the entire amount. A caller can check that amount
before deciding whether to require the pool at byte 96.

```typescript
const amount = sdk.fixedStructProjection("MultiBatchOperationWire", ["operation", "amount"]);
const pool = sdk.fixedStructProjection("MultiBatchOperationWire", ["pool"]);
const bytes = amount.read(tape, base);
if (bytes === null) throw new Error("short amount");
const value = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getBigUint64(0, true);
if (value === 0n) throw new Error("zero amount");
if (pool.read(tape, base) === null) throw new Error("short pool");
```

Rust uses `fixed_struct_projection(metadata, "MultiBatchOperationWire",
&["operation", "amount"])?` and `amount.read(tape, base)?`. Rust borrows
the chosen field and returns `None` on a short prefix. TypeScript copies
the field and returns `null` on a short prefix. A path must name at least
one field. An unknown path, an unsupported layout or a noncanonical
selected boolean is an error. The TypeScript base must be a nonnegative
safe integer. A read leaves all unselected fields unchecked and permits
trailing bytes.

### Selecting the payload from serialized witnesses

When the input is a list of witness byte strings, resolve the physical
slot first. A group index of one may correspond to physical slot three.
The [native reader](../src/witness_payload.rs) and [generated reader](../src/cli/witness_payload.ts)
apply the selected owner and maximum before the first projection.

```typescript
const amount = sdk.fixedStructProjection("MultiBatchOperationWire", ["operation", "amount"]);
const found = amount.readWitness(witnesses, 3, { owner: "lock", maximum: 104 }, 0);
if (!found.ok) throw new Error(found.error.name);
const bytes = found.bytes;
```

For one field, Rust uses `amount.read_witness(&witnesses, 3, view, 0)` with
`WitnessBytesViewType { owner: WitnessBytesOwner::Lock, maximum: 104 }`.
The final argument is the record base **within the payload**. The result
retains `slot`, `view`, `payload_offset` and `payload_length`. Both
`payload_offset` and the selected field's `offset` start at byte zero
of that serialized witness. For a Lock starting at 20 and a record
starting at 3 within it, the amount starts at 55. Rust borrows the field.
TypeScript copies only those eight bytes. No adjacent field can supply
a missing byte.

A short projection reports `bounds-check-failed` after resolving the
owner and maximum. Rust keeps these errors in `WitnessProjectionError::Reader`
and TypeScript returns `ok: false`. An invalid selected boolean is a
separate SDK codec error, reported as `WitnessProjectionError::Codec`
or a TypeScript exception. A caller that wants a protocol error for a
short field can map that specific reader error at the point of use.

To reuse the whole payload across several projections, call
`witness_payload::bounded_witness(&witnesses, 3, view)` or
`sdk.boundedWitness(witnesses, 3, view)` once. This returns the payload
start in `offset` and the selected bytes in `bytes`. Rust borrows them
and TypeScript takes one snapshot. Each projection's `read` uses a
base relative to that payload.

| Owner | Selected bytes |
| --- | --- |
| `raw` | Entire witness, without interpreting its contents |
| `lock` | WitnessArgs.lock |
| `entry` | WitnessArgs.input_type |
| `output_type` | WitnessArgs.output_type |

The maximum ranges from 0 through 65,536. A missing slot reports
`syscall-failed`. For a table the readers check the total size and
ordered offsets first, then the presence and length word of just
the selected field, then its maximum. A final offset beyond the table
reports `witness-field-truncated`. Invalid framing reports
`witness-malformed`. Absence reports `witness-field-absent`. A present
empty field succeeds even at a zero maximum. An oversized payload
reports `witness-bound-exceeded`. A short but well-framed payload can
still satisfy an early field read. These host results cannot establish
the actual group membership or a successful VM read.

### Reading a DAO rate once

When the protocol needs the rate and assigns an error to a missing header,
bind the result of one read. The payload remains in scope on success.

```cellscript
module history;
error History { Missing = 2, }
pub action verify() {
    let input = source::group_input(0);
    require let Option::Some(rate) = dao::try_input_accumulated_rate(input) else History::Missing;
    require rate > 0;
}
```

An absolute input, group input or immutable typed input view selects the
creation header. One `LOAD_HEADER` requests eight bytes at offset 168.
On success the node reports 40 remaining bytes. The result is
`Option::Some(rate)` with all 64 bits preserved, including a zero rate.
Only `ITEM_MISSING` yields `Option::None`. The example assigns that case
exit 2. A bad index, wrong reported width or other syscall failure still
terminates with 44, 4 or 1 respectively. Use `match` for a nonterminal
absence path.

A frozen package records the private prelude declaration and its owner
when this reader introduces `Option<u64>`. Both assurance modes can
reconstruct the same artifact without adding a public type to the package.

### Detecting a missing input header

Use this guard when the protocol assigns a specific error to an absent
creation header. It checks the selected input, even when the transaction
lists unrelated header dependencies.

```cellscript
module history;
error History { Missing = 2, }
pub action verify() {
    let input = source::group_input(0);
    require ckb::input_has_header(input) else History::Missing;
    require dao::input_accumulated_rate(input) > 0;
}
```

An absolute input, a group input or an immutable typed input view supplies
the coordinate. The predicate issues one zero-capacity `LOAD_HEADER` and
checks the reported 208-byte width. A missing header returns `false`.
An invalid source or out-of-range index stops with 44, an unexpected width
with 4 and another syscall error with 1. The [node's source selection](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/script/src/syscalls/load_header.rs#L56-L109)
distinguishes an absent header from an invalid input. Only a successful
guard reaches the rate reader in this example. The rate reader performs
its own load, so omit the guard when its terminal failure is sufficient.

## Checking Script arguments

The [checked byte module](../examples/checked-bytes/checked.cell) works
with the packed size returned by `ckb::cell_lock_size` or
`ckb::cell_type_size`. When empty and wrong-width arguments have different
errors, read the size once and keep the checks in protocol order.

```cellscript
module key;
error Layout { Empty = 11, WrongWidth = 12, }
use cellscript::checked_bytes::{script_args_nonempty, script_args_exact};
pub lock verify() {
    let cell = source::group_input(0);
    let size = ckb::cell_lock_size(cell);
    require script_args_nonempty(size) else Layout::Empty;
    require script_args_exact(size, 32) else Layout::WrongWidth;
    let raw = ckb::cell_lock_args32(cell);
    require raw[0] != 0;
}
```

`script_args_exact(size, width)` accepts zero for an empty payload and
rejects widths that cannot fit in a Molecule Script before adding the
header size. Both predicates assume a canonical Script. A size cannot
establish the presence or identity of a Script. Read the payload from
the same source and field. The getter retains its own failure behavior.

`lock_arg_byte(cell, offset)` and `type_arg_byte(cell, offset)` use
payload-relative offsets. These are terminal reads. Offset addition is
checked, and a missing byte still fails in the underlying reader. Use a
prior length guard on the same field when a short argument must map to
a business error.

For a Type Script that might be absent, use `type_args(cell, width)` to
distinguish `Absent`, `Empty`, `WrongLength` and `Ready`, or
`type_args_equal(cell, digest, width)` for a Boolean match. When a prior
check has already established presence at the same coordinate,
`present_type_args_equal` skips the repeated presence query. It reads the
size first, so a missing Type Script stops with `CellLoadFailed` even for an
invalid width. Both comparisons require exactly 1 to 32 argument bytes
and compare them to the corresponding prefix of a 32-byte array.

When the protocol permits trailing arguments, use
`present_type_args_prefix32(cell, expected)` after establishing Type
presence. It compares the first 32 bytes and ignores any suffix. Fewer
than 32 bytes or a mismatch returns false, allowing the caller to choose
its own error. A missing Type or a failed read remains terminal. The
exact-width case uses the existing fixed getter. A longer argument only
needs its first 32 bytes compared. For arbitrary slices use
`compare` with `Region::Prefix` or `Region::From`.

For two known Type Scripts, `same_present_type_args(left, right)` compares
the complete arguments, including the empty case. It ignores both code
hashes and hash types. To bind the arguments to an OutPoint, pass the
transaction hash bytes and index separately. The helper requires exactly
36 bytes and reads the final four in little-endian order.

```cellscript
module origin;
use cellscript::checked_bytes::present_type_args_out_point;

pub action verify() {
    let first = source::input(0);
    let out = source::group_output_view(0);
    let hash = ckb::input_out_point_tx_hash(first);
    require present_type_args_out_point(out, hash.0, ckb::input_out_point_index(first));
}
```

When the OutPoint comes from an absolute input, use
`present_type_args_match_input(out, input_index)` to check the argument
extent before loading the input hash. A hash mismatch returns false
before the input index field is read. Both comparisons check each index
byte in wire order and stop at the first mismatch.

These helpers require the caller to establish Type Script presence before
reading sizes. A missing Type Script on a queried Cell stops execution.
Use `ckb::cell_has_type` first when absence should yield a business error.

See the [cost and failure comparisons](reports/0.40/SCRIPT_ARGUMENT_COST.md)
for two rewrites with signed local trials.

## Reusing transaction reads

The 0.40 context read optimization works on resolved IR. The compiler
examines the selected entry and its retained helpers for matching
producers and consumers. A module with an existing exact-read cache can
reuse its four windows during a single invocation. No cached value
survives an invocation. Source checks, declared runtime accesses and
ProofPlan obligations are unchanged.

| Producer | What a later read can reuse |
| --- | --- |
| Lock or Type Script size | Up to 256 bytes from the beginning of the serialized Script, including its header |
| Cell data size with a leading word reader | Up to 16 bytes of data, with the full reported length returned to the caller |
| Type presence | The complete 32-byte Type hash after a successful width check |
| Complete Cell count | Capacities of up to the first four Cells per source, or the first two Lock hashes for transaction inputs |

These are optimization limits. Longer Scripts, Cells and scans retain
their original bounds. The count always probes the end of the source.
Scan results share space with the Type Script window and are disabled
when that window is planned. In an eligible capacity scan plan with at
least two Lock hash call sites, the transaction input count reads the
32-byte Lock hash at each index. Only the first two hashes are retained.
Both Capacity and Lock hash are present on every Cell. A short field or
failed read cannot publish a partial scan. The shared Lock hash helper
checks the source, index, cache kind and completed count before copying.
Other sources, including group inputs, keep the capacity probe.
Typed properties with dedicated
machine contracts retain their own reads. A missing Type invalidates the
presence slot. It cannot produce a zero or stale hash.

Reads compare field kind and the full tagged coordinate. For example,
group input zero and transaction input zero are different keys. A
canonical fixed-array comparison or eight-byte reverse radix-256 loop
can use a window after proving the entire interval fits. A cache miss,
short prefix or unproved offset executes the scalar loop. Thus a mismatch
in the first available byte can still return false before a later
out-of-range read. Layout arithmetic, decoding and protocol errors stay
in source order. Programs should never rely on a cache hit.

The machine checker verifies the runtime helper bodies, including the
copy limits, success branches, tag decoding and slot publication. A
reissued executable still needs its own verification and runtime tests.

The [context read measurements](reports/0.40/CONTEXT_READS.md) compare
the Session Lock against Rust and record two sets of compiler and SDK
checks across twenty independent projects.

## Fallible source reads

Import the [checked byte module](../examples/checked-bytes/checked.cell)
as ordinary Edition 2027 source. The module uses existing enums, fixed
records, `SourceView` parameters and CKB readers. Include the file in the
source set. This example checks a three-byte big-endian field inside a
six-byte slice of the current Type Script arguments.

```cellscript
module inspect;
error Layout { NoType = 11, BadField = 12, WrongVersion = 13, }
use cellscript::checked_bytes::{ByteField, ByteStatus, Number, Region, Window, read_word};

pub action verify() {
    let slot = source::group_output_view(0);
    let area = new Window { region: Region::From(2), length: 6, };
    let word = read_word(slot, ByteField::TypeArgs, area, 1, 3, true);
    let missing = match word.result {
        Number::Error(reason) => reason == ByteStatus::Absent,
        _ => false,
    };
    require !missing else Layout::NoType;
    let decoded = match word.result { Number::Value(_) => true, _ => false, };
    require decoded else Layout::BadField;
    let accepted = match word.result { Number::Value(value) => value == 0x010203, _ => false, };
    require accepted else Layout::WrongVersion;
}
```

`ByteField` selects Cell `Data`, `LockArgs`, `TypeArgs`, `RawWitness` or a
WitnessArgs field (`Lock`, `InputType`, `OutputType`). Script readers address
the args payload of the canonical Script supplied by CKB. Raw witness
reads preserve the caller's encoding. A window describes a range relative
to the chosen field. It carries no pointer, ownership, or authentication.
Each call resolves its own source coordinate and validates the range.
String and digest conversions remain explicit.

| Operation | Contract |
| --- | --- |
| `inspect(slot, field, window)` | Return the field and range status. |
| `compare(slot, field, window, expected)` | Compare 1 to 32 bytes against the leading bytes of a raw `[u8; 32]`. A differing byte returns `Mismatch`. |
| `read_exact32(slot, field)` | Read one complete 32-byte field. The returned `Read32.result` holds `FixedBytes32::Value([u8; 32])` or `FixedBytes32::Error(ByteStatus)`. |
| `read_lock_args32(slot)` | The Lock argument branch of `read_exact32`. Its callee only uses the Lock Script, even when the call is retained. |
| `read_word(slot, field, window, offset, width, big_endian)` | Read 1 to 16 bytes inside the checked window. The result record contains either `Number::Value(u128)` or `Number::Error(ByteStatus)`. |
| `lock_at(index, width)` | Check an absolute witness index and the complete lock field. |
| `lock_present(index)` | Validate the entire three-field table and accept a present lock, including a present empty lock. |
| `lock_covers(slot, minimum)` | Check a complete WitnessArgs table at an explicit source and require at least this many lock bytes. Zero still requires the lock to be present. |
| `lock_end_matches(slot, width)` | Check only the declared end of the lock interval. A subsequent bounded decoder still owns the framing and length checks. |

Use `lock_covers(source::group_input_view(0), 33)` when only a witness
prefix is needed. This confines the helper's effects to witness reads.
The general `inspect` function can retain conservative Cell and Script
reads from other field alternatives in its EffectFacts.

Validation uses this order.

1. `lock_at` and `lock_present` check the absolute witness count before a
   load. A missing Type Script or optional field returns `Absent`. A
   structured witness must have its declared total size, the canonical
   first offset, ordered intervals, and valid byte counts in **all**
   present fields. An invalid neighbor gives `Malformed` before absence or
   length of the selected field. A present zero-byte payload gives `Empty`.
2. `Region::Complete` requires the entire nonempty payload to match
   `length` or gives `WrongLength`. `Prefix` starts at zero and
   `From(offset)` allows an explicit start. Both permit a trailing suffix.
   An out-of-range slice gives `OutOfBounds`. A valid zero-length slice
   gives `Empty`.
3. The scalar width and comparison limit are checked before reading data.
   Invalid widths give `WrongLength`. The scalar must fit inside the
   window even when more bytes exist in the parent. Each bounds check
   orders the endpoints before subtracting them.
4. Only a successful read provides a value. Match the result and reject
   other branches explicitly. A failed syscall, VM limit or fatal decoder
   still terminates evaluation with its own runtime outcome. A mapped
   `require` only translates a false condition. To preserve a historical
   preflight followed by a fatal decoder, use `lock_end_matches` for the
   preflight. Keep the bounded read and its decoded-length check unless
   the exact nonempty Lock rule below applies.

After these checks, `read_word` uses one exact little-endian payload
read for 4 or 8 bytes from Cell data, a raw witness or a WitnessArgs
field. For 16 bytes it reads the high eight bytes first, then the low
eight, preserving the order of the original byte loop. WitnessArgs
framing reads are separate. The payload offset includes the selected
field's start and the window's displacement. Script arguments,
big-endian reads and other widths use individual bytes.

The fixed record transports the complete tagged result in caller-owned
storage. A [wide enum](reports/0.40/FIXED_SUM_RESULTS.md) returned directly
by a pure helper also uses caller-owned storage. Compare each
protocol's generated code and VM costs before replacing a specialized
reader. The general range and status checks can add work.

### Reading a nonempty Lock after a declared extent check

For a fixed nonzero width `n`, `lock_end_matches(slot, n)` checks the
minimum header size and the declared end at `20 + n`. It does not validate
the table. A subsequent **unconditional** bounded read on the same slot
checks the table size, first offset 16, interval order and the selected
Bytes count. On success the decoded length must equal
`(20 + n) - 16 - 4 = n`. A separate `.size` call would repeat the decode.

The [signed flag comparison](../tests/structured_witness_views.rs) uses
`encoded_size::<SignedWire>()` as both the expected width and the bound.
It projects the flag at byte zero before any further condition. Only the
declared extent mismatch returns a typed failure. Invalid framing, a bad
Bytes count and transport failures still terminate in the reader. The
comparison changes the policy length exit from 43 to 111 in a second
build because runtime truncation can also return 43.

This rule requires a real read. Constructing a view is lazy. Keep the
explicit length check when no read is guaranteed, when the field can be
empty, or when the preflight permits more than one extent. Validating a
flag leaves key binding and signature verification to the protocol.

### Binding a complete 32-byte field

Use `read_exact32` when the protocol assigns errors to field shape
and then consumes all 32 bytes. The caller can match specific failures
before binding the successful payload. This example follows the two
Perun Funds length decisions on a canonical Lock Script. The field is
known here, so the caller can select the Lock branch directly.

```cellscript
module funds;
error FundsError { NoArgs = 19, TotalSizeNotMatch = 13, PctsNotFound = 77, }
use cellscript::checked_bytes::{ByteStatus, FixedBytes32, read_lock_args32};
pub lock verify() {
    let field = read_lock_args32(source::group_input_view(0));
    require field.result != FixedBytes32::Error(ByteStatus::Empty)
        else FundsError::NoArgs;
    require let FixedBytes32::Value(raw) = field.result
        else FundsError::TotalSizeNotMatch;
    let channel = Hash::from_bytes(raw);
    let count = ckb::cell_count(source::input(0));
    for i in 0..count {
        let cell = source::input(i);
        if ckb::cell_has_type(cell) && ckb::cell_type_hash(cell) == channel {
            return true;
        }
    }
    require false else FundsError::PctsNotFound;
    true
}
```

The field selector and source remain together until the payload read.
The successful variant carries raw bytes. `Hash::from_bytes` is an
explicit interpretation by the caller. An absent Type Script or absent
optional WitnessArgs field returns `Absent`. Present empty fields
return `Empty`. Other lengths, including 33 bytes, give `WrongLength`.
The structured WitnessArgs cases validate all intervals before returning
any field, so malformed neighboring fields return `Malformed` first.
A missing source coordinate or failed transport keeps its runtime exit.
Use an absolute index presence check first if the protocol maps a missing
witness slot. A protocol that checks only a declared offset before a
terminal decoder should retain that order.

The [comparison cases](../tests/structured_witness_views.rs) cover the
seven field selectors, tagged payloads, the two Perun length exits and a
separate last-byte comparison. On the pinned protocol inputs the
[Perun comparison](https://github.com/CellScript-Labs/cellscript-perun/tree/def16a795c9cbc63ede5a590c43c55b8e59c4c94/research/checked-bytes-v17)
preserved all 13 exits. Named extent guards matched the manual image.
Returning the tagged bytes inside a record increased cycles and stack.
A separate [direct enum trial](reports/0.40/FIXED_SUM_RESULTS.md#ordered-decoder-errors)
matched the manual ELF on all 13 cases. It uses two ordered length
checks on a canonical Lock and returns `FixedBytes32` directly.
The [ML-DSA projection](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/e7b5bbb7e26f060a0d223dc91e13004b4eb9594d/research/checked-bytes-v17)
and [Spore reader](https://github.com/CellScript-Labs/cellscript-spore/tree/787799ec6bfd379875935d5595b2be2c7c9d8c3a/research/checked-bytes-v17)
passed their fixed-input cost checks.
The [Force Bridge study](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/8d2960c047592b93983204e06839cf013e5fa56e/research/checked-bytes-v17)
reused a checked witness offset and reduced total cycles by 46,639 across
101 fixed comparisons with identical child observations. These studies
use compiler revision `1cc0aca7`.

When a `match` produces the boolean used by `require`, its decision
records every distinct definition of that local. The checker reconstructs
the same ordered set before verifying the enforcement claim. A named
failure inside an arm still precedes any failure of the joined predicate.

## Checked boundaries

An immutable `SourceView` helper parameter carries one tagged coordinate.
A retained call passes that single word in a register or outgoing stack slot.
The metadata leaves `schema_pointer_abi` and `schema_length_abi` clear. The
independent checker reconstructs the word index for each view argument and
any following fixed result pointer. Source tags, group coordinates and
access permissions remain part of the original typed contract. This rule
applies only to `SourceView`. Schema-bearing loans keep their own ABI.

`ckb::cell_lock_hash` and `ckb::cell_type_hash` accept a `SourceView` and
return the complete Script digest as a `Hash`. For a schema-bearing Cell
view, use the nominal `.lock_hash` and `.type_hash` properties instead.

The standalone checker binds the admitted raw, consensus-field, exact-witness,
Script-argument and scalar-status helpers to their decoded machine contracts.
Streaming checks bind source selection, checked spans, chunk capacity,
reported length, output writes and stack restoration. Compression bodies retain
their independently pinned complete-body profile.

These finite instruction contracts do not establish arbitrary source
equivalence or application-specific production safety. Current evidence and
execution requirements belong to the [artifact boundary](CELLSCRIPT_VERIFIED_ARTIFACT_BOUNDARY.md),
[runtime ABI coverage](../crates/cellscript-artifact-checker/docs/RUNTIME_ABI_COVERAGE.md)
and [gate policy](CELLSCRIPT_GATE_POLICY.md).
