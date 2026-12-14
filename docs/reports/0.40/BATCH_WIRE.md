# Batch witness acceptance on Authoring v17

Issues #149, #150 and #155 share one [executable comparison](../../../tests/support/finance_batch_wire.rs).
All 19 focused tests passed on [1cc0aca7](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873).
The [finance reader](../../../examples/finance/concentrated-batch/src/lib.cell)
and the business entry points remain unchanged.

## Measured operation reads

The VM ran the same conversion to a business record with the existing
finance helper, field projections and full decoding. These measurements
use the normal compiler settings. The last input sets the high bits of the
amount, bound and price limit independently of the SDK's business limits.

| Input | Reader | Cycles | Instructions | Peak stack (B) | ELF (B) |
| --- | --- | ---: | ---: | ---: | ---: |
| Ordered 96 B | Finance | 7,210 | 2,683 | 2,336 | 3,864 |
| Ordered 96 B | Projected | 2,863 | 650 | 1,808 | 2,392 |
| Ordered 96 B | Decoded | 2,917 | 670 | 1,792 | 2,472 |
| Multi 104 B | Finance | 7,321 | 2,729 | 2,368 | 3,928 |
| Multi 104 B | Projected | 2,974 | 696 | 1,840 | 2,456 |
| Multi 104 B | Decoded | 3,033 | 718 | 1,824 | 2,544 |
| Multi high bits | Finance | 7,350 | 2,744 | 2,368 | 3,984 |
| Multi high bits | Projected | 3,003 | 711 | 1,840 | 2,512 |
| Multi high bits | Decoded | 3,062 | 733 | 1,824 | 2,600 |

In the separate raw record test, the handwritten wire control matched
`decode_at` on cost and read windows. With optimization disabled, the
full decoder in the business conversion cost more
than the finance helper. For the Ordered row it used 8,706 cycles and
2,496 B of stack against 7,358 cycles and 2,352 B. Both builds preserved
the order of reads and the first failure. Whole settlement cost needs
separate measurement.

## Layout and interpretation

The [Ordered encoder](../../../examples/finance_client/concentrated_ordered_batch.rs)
and [Multi encoder](../../../examples/finance_client/concentrated_multi_batch.rs)
supply the donation rows. A third fixture gives each word a distinct
value with its high bit set. The reader starts three bytes into the
witness so a mistaken absolute offset or alignment assumption is visible.

The complete SDK tapes exercise a second coordinate. Two wallets precede
the rows, with a payment in the first Ordered row and a donation to pool
zero in the first Multi row. The second row is the same swap on both
paths. It starts at byte 168 in Ordered and 288 in Multi. Multi appends
pool one. One step proof follows each swap. Both programs must select
absolute witness two after two decoys, return the quoted tick and fill,
and stop logical reads at the proof boundary. The physical cache window
may contain part of the proof.

The linked comparison runs the original finance helper, individual
projections and the decoded conversion at those same offsets. It keeps
both decoys complete while truncating only the selected tape. Each path
must accept either the complete tape or the exact row end. A missing
byte in either limb of the price or the payout prevents the operation
from returning. A complete operation with zero or seven pool bytes
returns the business value first and then fails the Multi pool read.

| Field | Offset in row | Encoded bytes | Business value |
| --- | ---: | ---: | --- |
| kind, owner, selector, recipient | 0, 8, 16, 24 | 8 each | u64 |
| amount, bound | 32, 40 | 8 each | explicit widening to u128 |
| price_limit | 48 | 16 | u128, low word first |
| closing_tick, steps, gross, payout | 64, 72, 80, 88 | 8 each | u64 |
| pool in Multi only | 96 | 8 | u64 |

The two compile-time widths must agree with 96 and 104 and the SDK row
constants. A dynamic collection or borrowed witness has no static packed
extent. The [grammar](../../CELLSCRIPT_AUTHORING_GRAMMAR.md#packed-witness-fields)
defines the fixed record boundary and the explicit length guard.

The business conversion has two typed controls. One projects fields in
the order of the existing reader. The other uses a complete decode and
then constructs the same business value. Both widen only `amount` and
`bound` to `u128`. Multi reads its pool separately after the common
operation, just as the current caller does. Both comparisons cover the
complete SDK row and each truncated word. A separate input replaces
the two amounts with `u64::MAX` and `1 << 63` and sets distinct price
limbs to expose sign extension and word swaps without asking the SDK
to approve an out-of-policy amount.

## SDK comparison

The [native comparison](../../../tests/support/finance_batch_wire_sdk.rs)
places the two donation rows back to back in a 200-byte fixture. This
concatenation is local to the comparison. The actual tapes retain their
separate framing. One fixture derives the two widths with `encoded_size`
and adds them in an array bound. Its control uses 96, 104 and 200.
Both must emit the same ELF, interface hash and Molecule schema manifest.

The [TypeScript comparison](../../../tests/support/finance_batch_wire_sdk.mjs)
checks both generated catalogs, splits the nested row and rebuilds
the original bytes in reversed property order. Each decoder must
reject the other row's length. The VM receives the bytes returned by
TypeScript, starting after a three-byte prefix. The observer expects
25 consecutive word reads. Both layouts passed.

Both SDKs also project every field from the second swap in the original
Ordered and Multi tapes. For each field, the test supplies every prefix
from zero available row bytes through the complete row, then the full
tape with its proof suffix. A projected amount needs 40 bytes. The price
needs 64, the nested operation 96 and the pool 104. Rust must return a
slice at the input address and TypeScript must keep the result unchanged
when the caller overwrites the input. The single-field SDK read selects
slot two and returns the same absolute field position at both nonzero
bases. Its TypeScript buffer must contain only that field.
The TypeScript encoder rebuilds
both swap rows from those projections. Resolving a pool on Ordered must
fail even when the tape contains enough proof bytes to fill a word.

The [bounded witness comparison](../../../tests/support/finance_batch_wire_payload.rs)
supplies 47 inputs to native Rust, [generated TypeScript](../../../tests/support/finance_batch_wire_payload.mjs)
and both compiler configurations. Each selects physical slot one after
a decoy. Eight lengths and values cover the raw witness and each of
the three WitnessArgs fields. Five additional table cases per field
cover absence, a short header, an offset past the end, a wrong length
on an already oversized field and an invalid length on a sibling.
For every input, direct projection and bounded payload selection followed
by projection must identify the same field or first reader error.
An unrepresentable field end must preserve an earlier framing error.
The amount read must stop at the selected field. A bad amount at
40 bytes returns 112 before a missing pool can return 111. Only the
native and generated readers also exercise a zero maximum, a missing
slot and an out-of-range maximum.

Another 24 cases place each SDK swap tape in each of the four payloads
at physical slot two. The other two slots remain complete. Each version
ends one byte before the amount is complete, exactly after it, or at the
end of the tape. These wrappers exist only in the comparison. The two
original transactions keep their raw tapes. The observer checks the
declared owner and maximum at reader entry, separates framing loads from
payload loads and compares the result against Molecule and both SDKs.
The eight-byte load must start at 200 or 320 within the payload. A short
amount must issue no payload load even beside a full sibling field.
The handwritten and projected paths must agree on costs in both builds.

Two protocol drivers use the same [bounded payload API](../../CELLSCRIPT_BYTE_ACCESS.md#selecting-the-payload-from-serialized-witnesses).
[CPC](https://github.com/CellScript-Labs/cellscript-cobuild/tree/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17)
checks proof ranges in the second witness at compiler `1cc0aca7`.
[Force Bridge](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/8d2960c047592b93983204e06839cf013e5fa56e/research/checked-bytes-v17)
compares the first witness in the measured and instrumented runs at compiler `1cc0aca7`.
Neither protocol uses the Batch operation layout.

Both witness comparisons passed. The Force Bridge overlay preserved the
packed transaction, resolved inputs and child measurements for all 101
fixed cases. In the separate Data2 series the fixture recomputes the
expected arguments bound to the Light image. The Light ELF matched
the control after the revision.

The [initial overlay](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/blob/c5749299027740f39345ac10af18dd1f324dbb57/research/checked-bytes-v17/cost.json)
increased cycles for 63 fixed cases. The [revised reader](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/blob/8d2960c047592b93983204e06839cf013e5fa56e/research/checked-bytes-v17/cost.json)
keeps the checked indices offset and reuses the group witness. The
comparison includes changes to RLP traversal and amount construction.
Group cycles fell from 14,657,723 to 14,611,084. No fixed case increased
under the original or revised comparison. The default packages retain
their original readers.

## Spore Type argument prefixes

The [Spore reader](https://github.com/CellScript-Labs/cellscript-spore/tree/787799ec6bfd379875935d5595b2be2c7c9d8c3a/research/checked-bytes-v17)
allows a suffix on the 32-byte Spore ID. Its cluster and agent checks
require an exact extent. The imported prefix helper evaluated the same
header-plus-width expression twice on the exact path. Each evaluation
added three instructions. The [shared library](../../../examples/checked-bytes/checked.cell)
now defines the complete extent once with `encoded_size::<Hash>()`.
The existing exact getter and longer prefix loop keep their read order.

| Fixed cases | Handwritten cycles | First checked reader | Named extent | Instruction increases before / after |
| --- | ---: | ---: | ---: | ---: |
| 50 Co-Build lifecycle | 2,286,823 | 2,273,019 | 2,272,070 | 25 / 0 |
| 53 Co-Build transfers | 3,057,111 | 3,056,688 | 3,056,051 | 29 / 0 |
| 50 native lifecycle | 1,795,422 | 1,795,422 | 1,794,759 | 0 / 0 |
| 37 native transfers | 1,211,867 | 1,211,867 | 1,211,645 | 0 / 0 |
| 6 native transport | 104,222 | 104,222 | 104,186 | 0 / 0 |

The Co-Build ELF measured 33,088, 33,032 and 33,008 bytes respectively.
Both checked readers used 64 fewer peak stack bytes than the control.
The native entry shares the mint ID comparison. Its ELF fell from 29,152
to 29,128 bytes. The named extent saved 16 stack bytes in 82 native cases
and left the other 11 unchanged. All 196 transaction and verdict pairs
matched, with identical syscall counts. The compiler source was
`285c962a` for both readers. The named extent was the only change to the
first checked reader. These fixed VM measurements do not establish
deployment or signing equivalence for the replacement images.

To reproduce, use a disposable checkout of the linked Spore revision.
In `research/checked-bytes-v17` keep `source.rev` and `src/spore.cell`
fixed. Set `compiler.rev` to the full current CellScript commit and copy
its `examples/checked-bytes/checked.cell` to `src/checked.cell`. Follow
the study's replay instructions with the pinned SDK. The original
compiler and first checked comparison remain in that checkout's history.
The [Type prefix regression](../../../tests/structured_witness_views.rs)
also compares short, exact and suffixed inputs to an independent literal
extent under the same compiler, including last-byte mismatches.

## Returned bytes

The VM observer uses the [checked call range](../../../crates/cellscript-artifact-checker/src/fixed_results.rs)
to locate the first instruction after the helper restores the caller's
stack. Before the caller reads a field, the observer copies the result
from the caller's buffer. The expected bytes come from the input row.

The dedicated wire helpers keep the call boundary by disabling inlining.
A second build disables all optimizations. The caller checks only `kind`.
Each ELF must return the original 96 or 104 bytes both for the SDK row
and when every byte following `kind` changes. A missing final byte or
word must prevent the helper from returning.

For the three business readers, a retained call must return 112 bytes
after twelve successful word reads. The expected value inserts eight
zero bytes after each of the two amounts. The price and remaining bytes
keep their order. A missing Multi pool word must fail after this return.
If normal compilation inlines the helper, only the logical word, field,
exit and cost checks apply. Disabling optimizations must retain the call.

The [record storage pass](../../../src/ir/aggregate_storage.rs) can
forward immutable scalar fields from an unused record pack to a second
fixed record or a widening conversion. All surviving uses of each
snapshot must follow it in the same block. A second write, an escaping
reference or an unhandled use keeps the snapshot. The pass leaves reader
calls and arithmetic in place.

## First failure

The [field comparison](../../../tests/support/finance_batch_wire_failures.rs)
assigns separate test errors for a short field and a wrong value at each
of the 11 Ordered fields and 12 Multi fields. It checks 46 rejecting
prefixes and two complete rows per compiler configuration. For each
field, one prefix ends a byte early. Another ends exactly at that field
and changes its final byte. The value failure must take precedence over
every missing later field. These test codes stay local to the fixture.

The observer looks up the executed instruction in the checked failure
exits and follows its machine block to the typed protocol error. It
compares module, declaration, variant and signed exit with the expected
assignment. A reader exit with the same numeric code cannot satisfy this
comparison. The handwritten and projected readers must agree on each
logical read and physical window. The normal build must also meet the
cost limits below.

The transaction harness reads the signed byte from CKB's typed
`ScriptError::ValidationFailure`. Other verification failures have
no script exit and use `NO_SCRIPT_EXIT` outside the signed byte range.
The first short-field case deliberately expects `-1`. Exhausting the
cycle budget must never satisfy that expectation.

The [shared exit fixture](../../../tests/support/finance_batch_wire_failures.rs)
assigns 1 to `Amount::Zero`. With 39 available bytes the raw amount
read must exit with 1 before returning. With 40 zero bytes the read must
return and the business predicate must exit with 1. Only the latter
path may have a typed protocol site. The native and
[generated SDK](../../../tests/support/finance_batch_wire_failures.mjs)
must report both catalog matches for 1, distinguish the two signed
endpoints and leave an unassigned negative code unexplained. These
diagnostics and the machine comparison passed.

Use an invalid first word and vary only the length. The expected outcomes
below belong to the fixture. Error 112 identifies the business predicate.
A short word terminates inside the reader with `SyscallFailed`. Offsets
in the table are relative to the row.

| Available bytes | Select kind | Select operation | Decode Multi |
| ---: | --- | --- | --- |
| 8 | 112 | short at 8 | short at 8 |
| 48 | 112 | short at 48 | short at 48 |
| 56 | 112 | short at 56 | short at 56 |
| 96 | 112 | 112 | short at 96 |
| 104 | 112 | 112 | 112 |

A separate guarded path maps an insufficient amount or price extent to
111. At 40 bytes an invalid amount must still return 112 before the price
guard. A complete following WitnessArgs field cannot extend a short lock.

At literal base three the amount guard compares the witness length with
43. The handwritten control uses the same single comparison and reads at
35. Both variants must report 111 at 39 row bytes and read the amount at
40. When the base is the largest `u64`, a failed size query on a missing
witness must still produce `SyscallFailed` before any mapped error.

The linked reader accepts a `SourceView`, constructs a Lock view bounded
by the Multi width and passes it to a private helper. Group members occur
at transaction inputs one and three. An absolute index of one reads the
first member. A group index of one reads the second. The comparison
supplies a valid decoy at the other coordinate and varies the selected
Lock between a valid amount, a wrong amount, seven available bytes and
an absent field. It checks the encoded source at the logical reader and
the actual index and source at every syscall, including a failing read.

The bounded Lock comparison distinguishes a failed reader return from
an exit inside a raw witness reader. It checks the Lock owner, maximum
of 104 bytes and relative offset on entry. It then separates the size,
table and length reads from each eight-byte payload load. The adjacent
`input_type` contains 112 bytes of `0xa5`. No payload request may cross
into that field, including when just the high word of the price is short.

| Lock input | Expected reader status | Permitted payload offsets |
| --- | --- | --- |
| Absent | `WitnessFieldAbsent` | None |
| Present but empty, or 39 bytes for amount | `BoundsCheckFailed` | None |
| 105 bytes | `WitnessBoundExceeded` | None |
| Inconsistent table size | `WitnessMalformed` | None |
| Last table offset beyond the witness | `WitnessFieldTruncated` | None |
| 48 to 55 bytes for price | `BoundsCheckFailed` | None |
| 56 to 63 bytes for price | `BoundsCheckFailed` | 48 |
| 64 to 104 bytes for price | Success | 48, 56 |

## Required observations

Run the focused suite with `cargo test --locked -p cellscript --test finance_concentrated_pool finance_batch_wire -- --nocapture`.
Inspect the independently checked bundle and the Type VM replay for both
normal compilation and disabled optimizations.

* Compare each actual witness load's source, index, offset, length reply,
  status and copied bytes against the input. Cache prefetch may include
  bytes beyond the selected field. Match every returned word to a prior
  window and the original witness bytes.
* Truncate each word to zero and seven available bytes. Require the
  expected successful prefix and exactly one additional attempted word.
  For the raw reader that word must still be pending at VM exit and
  the last load must have returned fewer than eight bytes at its offset.
  For a bounded Lock the reader must return the exact error before
  the caller exits. The rejected word must have no payload load.
* Match the transaction exit to the selected group's exit and the stepped
  cycle total to the ordinary group measurement. The handwritten wire
  control requires equal cycles, instructions, peak stack, load windows
  and ELF length. Against the existing finance helper, normal compilation
  must preserve logical reads and first failure without increasing cycles,
  instructions, peak stack, witness loads or copied bytes.

These checks concern the isolated operation reader. They cannot establish
the cost or behavior of an entire settlement transaction.
