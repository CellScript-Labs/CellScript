# Unified compilation strategy

Status: candidate implementation; backend integration acceptance is pending.

Normal artifact compilation uses `cellscript-unified-v1`. Standalone files,
packages and release builds use the same optional transformation set.
`--release` does not select another optimization strategy. Output directories,
debug information and target selection retain independent purposes.

The strategy includes syntax-local constant folding and propagation, bounded
inlining, unused function and binding elimination, exact Cell-data and source
byte equality lowering, repeated exact-read hot-cache selection, immediate stack
reload elimination and scalar branch fusion. Required validation, overflow
checks, failure propagation and memory boundaries remain mandatory.

## Automatic resource selection

On the 0.42 branch one deterministic pass compares alternative RV64
sequences for a typed `u64` operand and literal. The evaluated left
operand is live in `t0`. Every alternative ends in `t0` before the
original result store. Only the baseline literal register `t1` may be
clobbered. None of the alternatives can add memory accesses, calls,
syscalls, frame slots or new exits. Bodies with checker-specific scalar
instruction contracts keep their established lowering.

The [planner](../src/codegen/selection.rs) validates the algebraic
precondition of every candidate in all build modes. Low-word
multiplication permits a shift or a shifted sum or difference with a
common power-of-two factor. Unsigned division and remainder require a
nonzero power-of-two divisor. Logical shifts, low-bit extraction and
sign-extended immediate masks preserve the full 64-bit value. A dynamic
or zero divisor keeps the existing failure checks. Signed and wide
arithmetic remain on their existing paths.

The four separate ceilings are instruction cycles, text bytes, temporary
registers and branches. The assembler supplies literal width. To allow
for VM fusion, the baseline credits a literal with only one cycle and
excludes any shared cold handler. Every candidate needs a strict gain
in at least one coordinate and no increase in any other. A tie preserves
the incumbent. Multiplying by nine uses two instructions with lower
modeled cycles. For ten the three-instruction alternative would add a
word, so the original multiply stays.

The same check can admit a heavily shared single-operation scalar helper
beyond the existing duplication allowance. Every call must be a direct
entry use of an evaluated scalar variable with an existing result slot.
Reserve only two words, three cycles, one temporary and one transfer
from the call. Callee work and saved frames provide no extra allowance.
Ordinary replay legality, effect inference, reachability, frame validation
and independent evidence requirements still apply. Rebuild using the
new cache generation. Previous source and ABI versions remain in force.

The [native profiler](CELLSCRIPT_ABSTRACTION_REVIEW.md#inspect-compiler-choices)
can replay the selected artifact and its isolated control. Measurements
remain separate from deterministic compilation. The measured limits in
the cost corpus and the matched controls still apply to the entire
artifact. A local choice gives no blanket guarantee on unmeasured paths.

## Runtime frame allocation

Actions, Locks and ordinary functions keep typed locals, copied results, read
caches and outgoing call arguments at their selected offsets. The emitter
tracks which temporary regions the body requests, including parameter spills.
It validates the final storage plan and emits the prologue and shared epilogue
with the same 16-byte aligned size. The lowering record carries that size.

| Body requirement | Temporary area | Scratch area |
| --- | ---: | ---: |
| Neither region | 0 | 0 |
| Expression temporaries alone | 128 | 0 |
| Runtime scratch or checked fixed-record indexing | 128 | 1,040 |

The last case reserves both 512-byte buffers and their eight-byte lengths.
The independent record-index check bounds each copied result against the
start of this region even when the index reads a local array. The expression
area stays at its original offset when scratch is absent. Entry wrappers
and handwritten runtime helpers keep their own frames. A smaller function
frame can change code identity and sometimes eliminates address arithmetic.
Rebuild the ELF, sidecars and deployment metadata together.

## Zero-cost abstractions

Named argument labels and named array bounds resolve at compile time. The
standard compiler strategy also erases eligible ordinary function calls using
their validated, concrete IR. It can replay checked arithmetic, booleans,
fixed arrays, tuples, records, enums, and nested control flow.
Generic specializations and functions linked from other modules and packages
use their resolved bodies. For an explicitly selected action, Lock, or named
artifact, the compiler counts call sites within the selected callable closure.
Tagged artifacts include all variants and common checks. A single-use helper
in that closure may replay up to 96 typed steps, including the cost of nested
replay. This bounds changes to caller frame and value storage. The compiler
budgets duplicated bodies and uses an explicit continuation stack to replay
acyclic call chains. Whole-module source validation precedes replay. Physical
Cell bindings are resolved and checked against the resulting bodies. The
public interface records source declarations, and the checked artifact records
the emitted bodies.
A shared scalar helper with a branch, loop or nested helper can replay at each
call site when its reachable body, including the expanded scalar callees, fits
16 instructions and terminators. Tail forwarding of parameters or literals
shares the terminal body's cost. Replay emits a loop body and its backedge
once per call site and gives each call its own local state. The compiler
requires proof that every wide argument at each call site is already readable.
A fixed entry witness, an already materialized scalar, or the result of another
proven scalar helper can supply that proof. The compiler follows ordinary
parameter forwarding across the resolved call graph. At a control-flow join
it requires initialized storage on every reachable incoming edge and carries
forward the parameter requirements from all those edges. The incoming values
can differ. A work limit bounds this analysis, with block-local proofs available
after the limit. Short straight-line native scalar programs can use the same
allowance. Replay preserves argument snapshots, control-flow entry and the
order of checked arithmetic.
Small scalar helpers can read fields of fixed records passed by value or
shared reference. Eligible records can contain fixed arrays, tuples, nested
fixed records and fixed payload enums with no linear payloads. The call-site
proof follows owned storage, copies and read-only references. An inlined
control-flow body can reuse an immutable field already available in the caller.
When a record has no remaining consumer, the compiler can remove the pack and
the unused storage that feeds it after proving those inputs are already
readable. Executable initializers and
index checks still run, and a live enum match keeps its tag checks and payload
reads. Proven copies of immutable fields can forward to scalar arithmetic, and
the remaining scalar locals can use consecutive slots. In scalar-only artifacts,
unused descriptors for these records are omitted from the ELF. The compiler
selects the entry's layout dependencies before erasing record storage. The
typed record keeps the concrete layouts and generic instances in that
dependency closure even when the entry no longer copies or stores their values.
Branch fusion can also route each local enum constructor directly into the
corresponding `match` arm. It follows forwarded constructor values and nested
enum projections when the selected tags are determined on every incoming
path. A shared arm still runs once per selected path and takes its scalar
payload bindings from the incoming edges. An arm can reuse scalar payloads
available in its producer, and a payload used after a write to its source
keeps a snapshot. Initializer evaluation remains on its original path,
including checked arithmetic that can fail before the match.
When the chosen constructor and its nested payloads are known in the
dispatch block, the compiler retains the evaluation prefix and erases
the known tags, dead scalar arms, and redundant result copies. It keeps
the original resolved effects and any blocks that anchor claims or loans.
Independent nested enum choices can feed the same outer constructor. The
compiler resolves those choices inside locally constructed fields and routes
their combinations through the original decisions in source order. It keeps
checked initializers in order even when they occur between local constructors.
It limits duplicated work and snapshots a captured payload before a later
initializer can overwrite it. Multiple fields can share the same captured
local enum. Analysis and substitution visit each shared constructor once per
rewrite, and both fields retain the value captured by its initializer. A known
local enum can also feed several match sites. The compiler proves that its
construction reaches each site, accounts for every use before erasing the
storage, and shares the original scalar snapshot across the matches when an
intervening write can change the source. A nested conditional can also
carry its original Boolean choices and scalar payloads across several
matches. The compiler forwards stable payloads to their selected arms,
keeps checked initializers on their original paths, and routes the first
match directly from the constructor branches when the match immediately
follows construction. Later matches reuse the captured decisions.
When separate selectors supply fields of one enum, each field retains its
own evaluation order and scalar captures. The match can share equivalent
decisions over those captures and skip a selector if it cannot affect the
chosen arm. Several fields can reuse one captured Boolean and its decision.
A write between the field captures preserves the separate values. An enclosing
choice can bypass a product of independent field choices. The compiler records
which tests constrain each alternative. Tests that the constructor would have
skipped add no condition. A test or payload can use the value available at
entry, the value at the producer join when it still agrees with the original
read, or a capture at its original site. Distinct reads of a mutable selector
can therefore keep distinct values. Checked scalar initializers and writes
to unaliased scalar locals stay on their original edges and run in source
order. When these locals feed the eliminated enum, initialized scalar slots
make the captured results available at the matches. Mutually exclusive
initializers can share a slot when they use the same fallback value.
Initializers that can run together keep distinct slots. A conditional product
can also retain a collection initializer. Its operations keep their original
blocks and owner slots, and any complete lexical loan keeps both of its
positions within the retained prefix. Branches that prepare the same
constructor can converge before construction. Each such region has one
entry. A path that can reach the selected constructor participates in
preparation. Paths that cannot reach a constructor stay on their original
blocks and edges, including early returns, runtime failures, and loops whose
execution can exhaust the VM cycle limit. The producer also keeps the original
backedges on paths that can reach the constructor. Default capture values
can be written on the paths that need them, and equivalent paths share the
same stores and continuation. An explicit
`require` retains its condition, direct successor IDs, and failure
binding. Its success block can lose dead constructor transport while
keeping the same entry. Match replay uses the selected constructor and
captured scalar result. Branches can make ordinary calls before they converge.
Calls keep their original evaluation and result destinations, including calls
with fixed-record arguments by value or by shared reference and calls that
return a fixed record. An ordinary shared-reference argument can also carry
a collection view through these calls. Its alias and the caller's arena stay
in the original evaluation graph. A scalar slot can reuse a bypass payload
as its default when the input stays stable through preparation and every use
of it skips the slot's computed definition. When several paths or iterations
produce the payload, fusion can capture the value at the constructor read
and use the same slot for the bypass. This can eliminate a separate snapshot
of an input that changes between the matches.
A later choice may keep an ordinary call that takes fixed
values by value or through shared
references. The call still runs once on the selected path, and a wide return
can feed a payload from caller-owned storage. Fusion can run inside a lexical
borrow while preserving its original boundaries. When a choice contains a
complete borrow region, each copy of that choice preserves the borrow's start
and end around the same operations. The choice can also write to an existing
collection or drop it after the borrow ends. A collection created and dropped within
the choice can be replayed when its handles stay inside the choice and every
path to a constructor closes its lifetime. Each copy gets distinct owner
slots and matching lexical aliases. Each executed path preserves the member
operations and their checks in source order. The compiler then compacts the
surviving local slots.
A helper without a declared result can replay its checks and observations
directly into the caller. When the compiler retains the call, it preserves
the ordinary ABI with no destination local. Discarding the result of a
runtime observation does not discard the observation or its failure path.
An eligible wrapper can inline while keeping an ordinary call in its body.
The retained call follows the original argument and result ABI. A stable
borrow passed through an inlined wrapper can form its reference on the path
that executes the retained call.
When a wrapper tail-calls another helper with only parameters and typed
constants, the compiler composes the argument mappings before emitting code.
The length of that forwarding chain does not increase replay depth. Caller
arguments still evaluate in source order, even when the terminal function
drops or reuses a value. An owned snapshot can move to its final parameter if
that is its only use. The same rewrite can forward directly to an admitted
runtime operation while preserving its effect record and failure handling.
For a one-operation register-scalar body, the compiler estimates the words
for operand loading and the operation, including any required normalization.
When those fit within the argument loads and the two-word local call sequence,
the compiler can replay the operation at every site regardless of how many
times it appears. The cost calculation includes any composed argument mapping.
Checked `u128` arithmetic materializes a literal as two 64-bit immediates.
An aligned, compiler-owned `u128` local loads directly from its two stack
slots. The compiler can keep the left value in registers across a literal or
owned right operand. The entry codec validates the exact width of fixed
witness values. A read-only `u128` in the aligned prefix of its stack payload
can load two words directly when the callable is entered only through those
codecs. A validated fixed 16-byte pointer also permits two little-endian
CKB-VM loads at offsets zero and eight, even when unaligned. An ordinary
call or an element ending at the payload boundary needs no readable word
beyond that value. Schema-dependent addresses retain their layout checks.
The [context read plan](CELLSCRIPT_BYTE_ACCESS.md#reusing-transaction-reads)
applies the same full-extent rule to cached source ranges.
In counted Cell scans, the frame allocator can reuse a dead scalar slot
for a pointer to a fixed hash or a `u128`. Each payload retains its own
storage. Liveness includes loop back edges, and the destination cannot
overlap an operand that the emitter might read again. The allocator
excludes borrows, external calls and unclassified operations from this
layout.
Wide bitwise expressions write both limbs into owned storage. Equality
combines the differences between the two limbs, and ordering uses the
borrow from full-width subtraction. Neither comparison needs a branch
on the high limbs.
Ordinary helpers returning fixed tuples with more than eight fields and more
than eight encoded bytes copy the packed tuple into caller-owned storage. The
standalone checker derives the tuple extent from its typed declaration and
verifies the result pointer and both frame boundaries.

Both ordinary and inlined calls evaluate their arguments in source order. They
capture a by-value argument from a mutable local when a later argument may
reassign it. A binary expression captures its mutable left operand when its
right operand may reassign it. These rules also apply inside other arguments.
Inlined mutable parameters of supported fixed value types receive their own
storage. When an earlier argument needed a snapshot before a later argument
could reassign the original, the mutable parameter can take that storage
directly. The caller's original and the returned value keep separate lifetimes.
Evaluation still reports a trap in an argument whose value the helper discards.
When a scalar forwarding helper discards a value, the compiler can skip its
snapshot while preserving evaluation of the argument.

The compiler can project a read-only borrow directly from a fixed value whose
storage stays stable through argument evaluation. By-value fixed records
preserve their snapshot when the caller changes the original after the call.
Wrappers around supported read-only runtime operations can be erased while
retaining the operations, their inferred effects, and their failure behavior.
Read-only operations on an allocated collection can also inline into the
caller's control flow, including branches and iteration inside a whole-owner
lexical borrow. Replay maps those loans to the caller's arena and preserves
their lexical endpoints when all paths to a normal return pass through them.
An early return can bypass that endpoint, so the compiler closes the read-only
loan at the common continuation before the caller can write again. The artifact
checker binds each loan to the owner's typed source slot and checks its lifetime
on every path, including when a different scope used the same name.
When separate arena slots would exceed the 1 MiB invocation frame bound, the
backend can reuse a slot for the same collection contract after the previous
owner is dropped on every incoming path. The checker verifies this retirement
against the shared machine offsets and clears stale pointer provenance when
the next owner initializes the slot.
Eligible helpers can also bring construction, mutation, reads and retirement of
a private collection into the caller. If the resulting arenas still do not fit
the frame bound, code generation retries with private arena helpers in their
own frames. The emitted metadata describes the successful layout.
Typed transaction views retain their source and index when their helpers are
inlined. A bounded witness parameter carries the caller's source and index
through an ordinary call or return in one machine word. A read after a branch
selects the coordinate carried by the joined view. The artifact checker binds
each read to its typed operand, owner, byte limit, and offset and checks any
concrete coordinate in the metadata. Canonical Cell-data
comparison loops select their specialized runtime operation before inlining,
so erasing the helper preserves the fused comparison.

Exact 32-byte runtime reads and digests use a 32-byte destination and a
separate length word. A helper can write directly into the local's existing
fixed-value storage. Typed Cell-view hash properties keep their checked contiguous
length and digest extent. The document issuance and retirement fixture's inlined
entry frame drops from 3,008 to 1,920 bytes. The two-pool fixture's inlined lock
frame drops from 6,784 to 3,008 bytes. For an external scalar entry with a larger
owned frame, the checker follows the bounded constant instructions that form the
adjustment and stack addresses. It verifies the linkage saves, the frame pointer
and every incoming scalar spill against the decoded frame.

The typed rewrite runs with both `Inlining` and `DeadCode` enabled. Calls can
remain for runtime operations outside the admitted effect and type contracts
or duplicated bodies beyond the expansion budget. Consecutive checked `u128`
adjustments in the same direction can combine into one check when each removed
result feeds only the next step and the sum of the literal adjustments fits
in `u128`. This also applies to calls to a helper containing just the checked
operation. The rewrite preserves intermediate observations and stops at
lexical borrow boundaries, intervening operations and changes of direction.
In a run with dynamic amounts, the initial value and each dynamic amount
must already occupy owned, single-assignment storage in the same block.
The compiler can sum amounts with equal repetition counts before scaling
them, then apply the total in one checked adjustment. It rewrites the run
when this eliminates at least two checked operations. Each partial sum,
product, and final adjustment keeps the original overflow or underflow exit
code. A straight-line helper of up to 16 IR instructions containing wide
arithmetic, bitwise, comparison or shift operations can lower directly at
each call site when every argument is a literal, an already materialized
local or a fixed read-only witness parameter validated by the entry codec. The compiler
substitutes immutable copies and emits each operation in program order,
including checked operations whose result is unused. Shifts accept an
unsigned count of type `u8`, `u16`, `u32` or `u64` and keep the runtime range
check. Calls with inputs that may still require validation keep the call
boundary under this rewrite.

With three or more wide quotient or remainder sites in an artifact,
hand-written operators and inlined helpers share one register-only
restoring division routine. The caller checks its status before storing
either result. A zero divisor terminates with the ordinary numeric error.
The standalone checker verifies the complete shared routine and every
incoming status check. The native artifact cache uses generation v290 with
this lowering, exact-result storage and its entry-scoped layout evidence.

### CKB-VM measurements

The measurement suite compiles each abstraction and its hand-written equivalent
to ELF under strict executable admission. The standalone checker validates each
artifact. CKB-VM then runs the same witness inputs against both versions and
checks 29 expected exit codes, including rejected witnesses, overflow and an
unused argument that divides by zero. The cycle counts below are from accepted
transactions. The `.text` sizes include the entry and runtime code.

| Case | Baseline cycles | Current cycles | Hand-written cycles | Baseline `.text` bytes | Current `.text` bytes | Hand-written `.text` bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Argument labels | 3,736 | 3,736 | 3,736 | 1,144 | 1,144 | 1,144 |
| Named array bound | 3,974 | 3,974 | 3,974 | 1,196 | 1,196 | 1,196 |
| Immutable local forwarding | 3,771 | 3,730 | 3,730 | 1,192 | 1,132 | 1,132 |
| Generic `u128` forwarding | 4,353 | 3,898 | 3,898 | 1,680 | 1,000 | 1,000 |
| Generic fixed record forwarding | 4,318 | 3,737 | 3,737 | 1,400 | 1,144 | 1,144 |
| Checked `u128` addition | 4,944 | 4,219 | 4,219 | 2,184 | 1,100 | 1,100 |
| Argument evaluation order | 3,824 | 3,773 | 3,780 | 1,268 | 1,196 | 1,208 |
| Failure in an unused argument | 4,023 | 3,974 | 3,974 | 1,332 | 1,264 | 1,264 |
| Mutable scalar snapshot | 3,799 | 3,760 | 3,760 | 1,232 | 1,176 | 1,176 |

Eight current ELF hashes match the hand-written artifacts. The evaluation order
case generates a smaller `.text` section and takes seven fewer cycles. The
regression checks enforce the hand-written size and cycle bounds for each pair.

With `BranchFusion` enabled, an eligible short-circuit result can feed its only
consuming branch directly, including through local copies. The standalone
checker binds every branch of a fused `require` to its typed condition and
verifies the paths to success and assertion failure. The short-circuit
argument-trap case drops from 1,324 to 1,288 `.text` bytes and from 3,983 and
4,033 cycles to 3,962 and 4,009. The hand-written branch uses 1,308 bytes and
3,974 and 4,024 cycles. Both skip the right operand when the left decides the
result and preserve its division failure when evaluated. Chaining two local
short-circuit results uses 1,108 bytes and 3,602 and 3,646 cycles, compared with
1,136 bytes and 3,614 and 3,661 for the explicit branches. Using a local
short-circuit result as an `if` condition uses 1,148 bytes and 3,621, 3,662, and
3,665 cycles, compared with 1,188 bytes and 3,631, 3,678, and 3,678 cycles.

The settlement case combines named arguments, a generic fixed-layout record,
and checked `u128` arithmetic. It produces a byte-identical ELF with a
1,320-byte `.text` section. The two accepted inputs take 4,879 and 4,883 CKB-VM
cycles in both versions. Four rejected inputs exercise value checks and overflow.

| Composition | `.text` bytes in both builds | CKB-VM cycles per accepted input in both builds |
| --- | ---: | --- |
| Repeated checked helper | 1,192 | 4,536 |
| Helper calling a checked branch | 1,816 | 4,596 and 4,593 |
| Loop with local accumulation | 1,304 | 3,958, 4,066, and 4,012 |
| Generic and arithmetic helpers across linked packages | 1,360 | 4,386 |
| Borrowed record with checked wide division | 1,392 | 9,185 |
| Conditional witness read | 1,328 | 3,661 and 4,234 |
| Fixed record passed by value from a mutable local | 1,668 | 5,091 |
| Mutable record value parameter | 1,872 | 5,157 |
| Mutable array and tuple parameters | 2,428 | 6,314 |
| 144 checked additions in a single-use helper | 17,116 | 13,657 |
| Single-use branch with 144 checked additions | 53,672 | 36,862 and 17,588 |
| Two wrappers around a shared loop with validated inputs | 1,732 | 4,665 and 5,055 |
| Wrapper returning the fixed record from a shared callee | 3,488 | 9,292 and 8,440 |
| Wrapper returning the nine-field fixed tuple from a shared callee | 3,808 | 12,325 and 11,473 |
| 161 forwarding helpers that swap checked `u128` arguments | 1,100 | 4,220 |
| 161 single-use helpers that each add one `u64` | 3,064 | 4,856 |
| 161 single-use helpers that each add one checked `u128` | 1,152 | 3,979 |
| 24 calls to one checked `u128` increment helper | 1,080 | 3,943 |
| 24 calls to one checked `u128` decrement helper | 1,080 | 3,944 |
| 24 calls to add the same dynamic `u128` amount | 1,260 | 4,350, 4,350, and 4,347 |
| 24 calls to subtract the same dynamic `u128` amount | 1,260 | 4,351, 4,351, and 4,348 |
| 24 calls alternating between two dynamic `u128` addends | 1,376 | 4,684 and 4,684 |
| 24 subtractions using unequal repetitions of two dynamic amounts and a literal | 1,560 | 4,825 and 4,825 |
| 24 calls to add independent owned `u128` values | 4,248 | 12,261 and 12,261 |
| 24 calls to subtract independent owned `u128` values | 4,248 | 12,285 and 12,285 |
| 24 calls to add independent aligned witness `u128` values | 3,648 | 11,836 and 11,836 |
| 24 calls to add independent unaligned witness `u128` values | 8,856 | 15,342 and 15,342 |
| 24 calls to multiply by independent aligned witness `u128` values | 4,608 | 13,072 and 13,060 |
| 24 calls to divide by independent aligned witness `u128` values | 3,380 | 122,580, 92,389, and 92,074 |
| 24 calls to take remainders by independent unaligned witness `u128` values | 8,972 | 121,060, 96,159, and 95,844 |
| 24 calls to wide AND, OR or XOR helpers, measured separately | 2,872 | 11,402 per accepted input |
| 24 calls to wide equality or inequality helpers | 3,212 | 11,368 per accepted input |
| 24 calls to wide less-than or greater-than helpers | 3,308 | 11,392 per accepted input |
| 24 calls to wide less-than-or-equal or greater-than-or-equal helpers | 3,404 | 11,440 per accepted input |
| 24 calls to wide left-shift helpers with `u8` counts | 4,632 | 6,390, 6,270, 6,267, and 6,267 |
| 24 calls to wide right-shift helpers with `u16` counts | 4,920 | 6,972, 6,852, 6,849, and 6,849 |
| 24 calls to wide left-shift helpers with `u32` counts | 5,496 | 8,136, 8,016, 8,013, and 8,013 |
| 24 calls to wide right-shift helpers with `u64` counts | 6,648 | 10,464, 10,344, 10,341, and 10,341 |
| 24 calls to XOR then increment a `u128` | 4,608 | 12,436 |
| 24 calls to XOR then increment fields read from a fixed record | 4,608 | 12,436 per accepted input |
| 24 calls to the same helper with an unused nested record containing a fixed byte array | 4,608 | 12,436 per accepted input |
| 24 calls to the same helper with an unused fixed payload enum field | 4,608 | 12,436 per accepted input |
| Two calls to read a fixed byte array field at a witness-supplied index | 1,532 | 4,097 per accepted input |
| Two calls to match a record's fixed enum field and read its `u128` payload | 2,596 | 7,226 and 6,793 |
| 24 calls to increment then divide a `u128` | 5,116 | 118,059 |
| 24 calls to adjust a `u64` shift count and compare the wide result | 8,484 | 11,510 and 11,630 |
| 24 calls to a wide branch that selects an XOR or checked increment | 11,528 | 15,464 and 15,304 |
| 24 calls to the wide branch after selecting an initialized value | 11,952 | 15,659 and 15,499 |
| 24 calls to the wide branch after selecting between distinct wide inputs | 11,988 | 15,999, 15,926, 15,839 and 15,766 |
| 24 calls to XOR, divide and increment a `u64` | 4,856 | 10,190 per accepted input |
| Checked subtraction with both literal limbs above `i64::MAX` | 1,136 | 3,972 |
| 161 single-use helpers that each branch around `u64` addition | 7,588 | 7,944 and 6,817 |
| 161 calls to one `u64` increment helper | 3,064 | 4,856 |
| 161 calls forwarding a literal to a `u64` XOR helper | 3,064 | 4,856 |
| 161 calls to a Boolean negation helper | 2,252 | 4,196 |
| 24 call sites forwarding a constant to a checked witness helper | 4,116 | 5,830 |
| 24 call sites forwarding to the runtime witness count | 1,984 | 29,512 |
| Forwarded record used by both a mutable and an immutable parameter | 2,568 | 6,703 |
| Division check in a helper without a declared result | 1,176 | 3,784 |
| Division check via a borrowed record in a helper without a declared result | 1,212 | 3,915 |
| Allocated vector read through two nested lexical borrows | 8,052 | 9,674 |
| Allocated vector read after another scope used the same owner name | 9,188 | 9,647 and 8,094 |
| Conditional allocated vector read on nonempty and empty inputs | 4,684 | 6,457 and 4,592 |
| Conditional allocated vector read through nested lexical borrows | 4,684 | 6,457 and 4,592 |
| Early return and fallthrough across consecutive collection loans | 9,640 | 7,167, 11,890, and 12,744 |
| Empty collection loan followed by a write in the caller | 3,852 | 5,618 |
| Checked `u128` accumulation over an allocated vector with two and zero items | 7,764 | 12,897 and 6,171 |
| Private vector construction, indexed read and retirement in a helper | 4,532 | 6,592 |
| Private vector indexed read through a lexical loan before retirement | 4,548 | 6,603 |
| Branch and argument evaluation through nested helpers without results | 1,460 | 4,318 and 4,275 |
| 24 call sites forwarding to a discarded runtime witness count | 1,432 | 29,167 |
| 24 shared calls to a resultless division check after wrapper removal | 1,496 | 5,379 |

For 24 calls to a loop that applies an XOR and checked increment, the shared
helper compiles to 9,476 `.text` bytes. The explicit loops use 12,404 bytes.
With zero, one and three rounds at each call site, the helper takes 13,496,
15,644 and 19,940 CKB-VM cycles. The explicit loops take 14,814, 17,228 and
22,056 cycles. Rejected inputs cover assertion failure and overflow, and zero
rounds preserve an input that would overflow on the first iteration. An entry
branch that selects a shared loop through two wrappers uses 2,504 bytes and
5,144, 5,534 and 5,203 cycles. The direct branch uses 2,508 bytes and 5,146,
5,536 and 5,208 cycles.
Extracting the XOR and checked increment into an ordinary helper inside the
same loop uses 10,364 `.text` bytes and 13,772, 16,088 and 20,720 cycles.
All 24 call sites erase both helper frames. Adding 12 tail-forwarding helpers
between the loop and arithmetic leaves those costs the same.
Passing a borrowed fixed record through two wrappers to a shared loop uses
2,852 `.text` bytes and 5,910, 6,300 and 5,760 cycles. The source with direct
calls uses 3,020 bytes and 6,221, 6,611 and 5,941 cycles.

The two wide-input joins match their respective hand-written branches in
both cycles and executable size. Before the storage proof crossed the join,
the first case retained 24 calls and used 4,560 `.text` bytes. It took 21,861
and 21,711 cycles. The regression exercises both incoming edges with distinct
high and low limbs, assertion and overflow paths, and an overflowing initializer
on the edge that evaluates it.

Adding an unused fixed byte array, nested record, or fixed payload enum to
the record in the 24-site XOR and checked increment case produces the same
ELF as the hand-written scalar version. Before removing the enum storage,
the shared helper took 53,688 cycles and used 17,672 `.text` bytes.

In a separate 24-site case, each runtime branch constructs an enum and a
following match dispatches to checked addition or XOR and increment. Fusing
the constructor with the match takes 16,810 cycles and uses 15,188 `.text`
bytes. Explicit scalar branches take 16,818 cycles and use 15,220 `.text`
bytes with the same input. The original enum lowering took 56,929 cycles and
used 46,112 `.text` bytes.

The nested variant of this case selects an outer enum and an inner enum at
each site. It takes 18,721 cycles and uses 22,124 `.text` bytes. The explicit
scalar branches take 19,788 cycles and use 24,972 `.text` bytes. Materializing
both enum layers took 94,613 cycles and used 86,108 `.text` bytes.

An outer choice that constructs two independent enum fields on one path and
bypasses them on the other erases all six constructors across two matches.
Its `.text` is 3,584 bytes, compared with 11,348 before fusion and 3,656 for the
hand-written conditional. Across all eight Boolean inputs the fused artifact
takes 5,699 to 5,941 CKB-VM cycles. The hand-written version takes 5,723 to
5,999 cycles. The regression includes both limbs of the captured value, a
write between matches, and assertion and overflow outcomes. A companion case
retains a conditional division and removes all six constructors. Its `.text`
is 4,032 bytes, down from 11,872, and the hand-written version uses 4,144.
The bypass and division inputs take 6,100 and 10,817 cycles, down from 17,745
and 19,226. The hand-written version takes 6,127 and 10,894. Regressions
cover all eight Boolean inputs, a division before a sibling overflow, and
independent captures when two initializers run on the same path.

A conditional initializer that changes a later Boolean selector also erases
all six constructors. On the four original comparison inputs, it takes 6,149
to 10,887 cycles, with 4,132 `.text` bytes. The hand-written version takes
6,176 to 10,964 cycles and uses 4,244 bytes. Regressions cover a second write
between matches, two reads of the same selector around a write, and two
fields that capture a wide payload before and after it changes.

A temporary allocated collection in one of the initializers retains one
construction, push, read, and drop across the two matches. In the case with
an explicit borrowed read, fusion erases all six enum constructors and uses
7,660 `.text` bytes, down from 16,544. The hand-written version uses 7,744
bytes. The bypass takes 7,205 cycles and the borrowed read takes 13,815,
compared with 7,224 and 13,873 for the hand-written version. Regressions
preserve the loan and check both that division failure precedes an invalid
collection index and that bypassing the initializer skips both operations.

When the loan contains a branch that selects one of two reads before
converging at the constructor, fusion still erases all six enum constructors
and retains both loan endpoints. It uses 8,176 `.text` bytes, down from
17,296. Hand-written code uses 8,256 bytes. The branch with the largest
previous overhead takes 13,708 cycles, down from 26,483. The corresponding
hand-written branch takes 13,745 cycles. Adding a checked narrowing conversion
to the borrowed index preserves its terminal error path. All six constructors
still disappear. The narrowing and read take 13,975 cycles on the selected
success path, compared with 14,033 in the hand-written version. A
`require` inside the borrowed arm also keeps its original checked-runtime
claim binding and erases all six constructors. In that case the artifact
uses 8,204 `.text` bytes and takes 13,719 cycles on the local alternate
read, compared with 8,284 bytes and 13,756 cycles for hand-written code.
The same claim binding is preserved when a successful `require` directly
precedes the enum construction.

A loop inside the borrowed initializer also erases all six constructors. The
one-iteration path takes 13,858 CKB-VM cycles, down from 22,895, compared with
13,916 for the hand-written version. The `.text` section is 7,712 bytes, down
from 16,840, compared with 7,792 bytes for the hand-written version.
The regressions cover zero, one, and multiple iterations, the bypass path,
and a loop containing a `require` and two alternative reads. They check that
the original control-flow edges, borrow positions, and claim binding are
preserved, including the priority of division, bounds, and assertion failures.
A loop with an empty body also remains active: the selected infinite path
exhausts the VM cycle limit while paths that bypass the loop still terminate.

An early return can leave a conditional initializer without constructing its
enum. The same source can do checked division, borrow and drop a collection,
and enforce a requirement before returning. The regression verifies the
original loan positions and allocation operations and checks the priority of
division failure, bounds failure, and the requirement. The variant with the
borrow and requirement erases all six enum constructors, uses 7,620 `.text`
bytes, and takes 12,859 cycles on the successful early return through the
borrow. The hand-written version uses 7,724 bytes and takes 12,891 cycles.

Two branches can call the same ordinary helper and use its wide result after
they converge, with an early return and a borrowed collection loop in the
same initializer. The two call sites stay in place and all six enum
constructors disappear. The one-iteration path takes 16,332 CKB-VM Script
group cycles, down from 25,816, compared with 16,398 for the hand-written
version. The `.text` section is 11,184 bytes, down from 21,028, compared with
11,264 bytes for the hand-written version. The caller frame is 3,680 bytes,
compared with 6,576 for the materialized version and 3,728 for the hand-written
version. Regression inputs check both branch calls, wide result bits, the
early return, and division failure before collection bounds failure.

The calls can also take a collection view while the loan is active. The
one-iteration path then takes 21,749 CKB-VM Script group cycles, down from
31,249, compared with 21,815 for the hand-written version. All six enum
constructors disappear. The executable section is 12,532 bytes, compared
with 22,408 and 12,612 bytes. Regressions distinguish two arenas used on
different paths, pass both lexical and temporary shared references, and
check writes and drops after the borrow ends.

With two independent nested choices at each site, the optimized enum match
takes 24,180 cycles and uses 41,260 `.text` bytes. The corresponding scalar
branches take 26,928 cycles and use 48,952 `.text` bytes. Materializing both
choices took 211,317 cycles and used 209,168 `.text` bytes.

When the later choice calls an ordinary helper, the fused enum match takes
45,549 cycles and uses 70,292 `.text` bytes across the same 24 sites. The
explicit scalar branches take 46,747 cycles and use 73,464 `.text` bytes.
The original tagged form took 225,503 cycles and used 222,492 `.text` bytes.

Passing a shared reference to a fixed record in the later call takes
64,145 cycles and uses 73,584 `.text` bytes after fusion. Explicit scalar
branches take 65,349 cycles and use 76,956 `.text` bytes. The original tagged
form took 245,369 cycles and used 230,400 `.text` bytes.

In a six-site case, a later choice creates a lexical collection borrow.
When the borrow starts and ends in one block, the tagged form takes 24,814
cycles and uses 28,816 `.text` bytes, compared with 26,232 cycles and 32,580
bytes for explicit scalar branches. With a short-circuit condition spanning
the borrow across blocks, the tagged form takes 24,268 cycles and uses
27,072 `.text` bytes, compared with 25,624 cycles and 30,728 bytes. The
original tagged forms took 70,489 and 70,131 cycles respectively.

Adding a checked vector push after the loan ends takes 39,900 cycles and
uses 63,960 `.text` bytes with the fused match. The explicit scalar branches
take 41,342 cycles and use 67,880 bytes. Materializing the enums took 81,189
cycles and used 81,936 bytes. The paired regression also tests a write to the
new element, the order of the read and writes, and full or empty collections.

In a six-site case with a temporary vector in each later choice, the enum
form takes 44,549 CKB-VM cycles and uses 81,520 `.text` bytes. The hand-written
branches take 45,868 cycles and use 85,252 bytes. Before replaying the closed
collection lifetimes, the enum form took 83,510 cycles and used 90,584 bytes.
The typed records contain zero enum constructors after fusion, down from 36.
The paired regression also checks borrowing the temporary itself, dropping
it on both selected branches, bypassing its creation, and preserving the
priority of division and collection bounds failures.

In a six-site case where a direct outer constructor feeds its match and a
later choice drops an existing vector after a lexical read, the enum form
takes 28,908 CKB-VM cycles and uses 39,864 `.text` bytes. The hand-written
branches take 29,794 cycles and use 42,128 bytes. Materializing the enums
took 70,402 cycles and used 69,708 bytes. The optimized typed record has
zero enum constructors, down from 30. The paired regression exercises
all selected arms and the empty-vector failure on either earlier choice.

The following six-site cases match the cycles and `.text` size of their
hand-written scalar equivalents. Each optimized typed record has zero enum
constructors.

| Constructor before the match | Previous cycles / `.text` bytes | Optimized cycles / `.text` bytes |
| --- | ---: | ---: |
| Known scalar payload | 37,842 / 6,452 | 31,032 / 2,036 |
| Known nested payload | 44,889 / 11,904 | 31,032 / 2,036 |
| Wrapper with one runtime-selected enum field | 26,631 / 16,164 | 5,006 / 2,564 |
| Runtime-selected enum next to a locally packed field | 36,003 and 35,895 / 19,628 | 4,951 and 4,951 / 2,544 |
| Runtime-selected enum with a later checked local initializer | 63,340 and 63,257 / 21,556 | 32,036 and 32,046 / 4,332 |

The regressions run both dynamic alternatives and keep division-by-zero
and overflow failures in their original order. A nested case checks the
payloads captured in an earlier choice and an earlier local constructor
when an interleaved initializer mutates their original source. The tests
also check that an unselected arm with a declared context effect retains
its existing contract.

In a single match where two fields reuse one locally constructed enum next to
a runtime-selected field, fusion reduces the two successful runs from 10,300
and 11,653 cycles to 4,370 and 4,347 cycles. The `.text` size falls from 4,180
to 1,404 bytes. Both measurements match the hand-written arithmetic. Tests
also cover two uses of a nested constructor when its payload source changes
after capture.

When two matches read the same known enum before and after its payload
source changes, sharing the original scalar snapshot takes 4,683 CKB-VM
cycles and uses 1,408 `.text` bytes, matching the hand-written version.
Materializing the enum took 6,497 cycles and used 2,772 bytes. The typed
record has zero enum constructors after the rewrite. When the same known
value feeds matches on opposite sides of a runtime branch, both forms use
2,192 bytes and take 4,778 and 4,765 cycles on the two paths.

When a runtime branch chooses the variant before two matches read it, the
optimized code and the hand-written version both use 2,928 `.text` bytes
and take 5,703 and 5,481 CKB-VM cycles. Materializing the enum used 4,300
bytes and took 7,710 and 7,944 cycles. The optimized typed record contains
zero enum constructors. Regressions also check a reassigned selector,
variants with distinct scalar payload layouts, and checked initializers
that run only on their selected branch.

For a three-variant nested choice read by two matches, the enum form uses
3,544 `.text` bytes and takes 5,884, 5,894, and 5,672 CKB-VM cycles. The
hand-written conditionals use 3,592 bytes and take 5,896, 5,928, and
5,706 cycles. The materialized version used 5,700 bytes and took 8,105,
8,790, and 9,027 cycles. A four-leaf regression checks a nested division
that executes only on its selected path, an intervening selector write,
and shared arms whose result needs no later test of that selector.

When two separate fields are selected before two reads of the same enum,
the four paths take 5,662, 5,894, 5,662, and 5,894 CKB-VM cycles and use
3,544 `.text` bytes. The hand-written scalar version takes 5,682, 5,924,
5,682, and 5,936 cycles and uses 3,600 bytes. The earlier materialized
version used 10,252 bytes and took 18,942, 15,441, 17,057, and 13,581
cycles. The optimized typed record has zero enum constructors, down from
five. A paired regression also checks a write between field initializers,
selector reassignment between matches, and the order of division and
overflow failures.

At 24 sites, the multi-block read-only borrow case takes 81,679 cycles and
uses 111,404 `.text` bytes with fused enum matches. The corresponding scalar
branches take 84,279 cycles and use 118,444 bytes. The independent checker
consumes the machine CFG in address order and retires old states once pending
paths can no longer return to them. It retains merge states in backward-edge
ranges for loop convergence. Entry-wide ProofPlan links appear once per
entry. The enum and scalar lowering records use 2,637,681 and 2,723,571 bytes
respectively, within the same 4 MiB production limit.

The 161 forwarding helpers produce a byte-identical ELF to the explicit
subtraction. The 24-site case erases both forwarding functions and lowers
the checked addition at each site. Duplicating a forwarded record keeps
the original snapshot visible to the immutable parameter and preserves a
division failure in an argument the terminal function drops.

The `u64` addition chain previously retained one machine call, used 3,128
bytes and took 4,900 cycles. All three single-use chains now erase every
ordinary call in the standard build. The `u128` test also exercises overflow,
and the conditional test executes both the addition and the bypass paths.
In the `u128` case, the previous build with a retained call used 84,144 bytes
and 52,343 cycles for the input `7`. Expanding the whole chain with byte-wise
literal loads used 87,028 bytes and 53,740 cycles. Loading literals as two
immediates brought both versions to 57,404 bytes and 38,928 cycles. Combining
the consecutive additions leaves one checked addition in both versions, using
1,152 bytes and 3,979 cycles. The shared increment and decrement tests also
exercise overflow, underflow and incorrect expected values.
The separate shared `u64` increment test previously retained all 161 calls
and used 3,128 bytes and 9,220 cycles. The operation now replaces each call
and produces a byte-identical ELF to the hand-written additions.

The helper without a declared result previously used 1,232 bytes and 3,823
cycles for the division check. The standard build now evaluates the division
in the caller and still rejects division by zero. The nested check also tests
the snapshot of an earlier argument, a skipped branch, and failure in an
unused argument. The discarded witness count preserves the inferred read effect.

The mutable record helper with its ordinary call frame uses 1,984 bytes and
5,232 cycles. The mutable `u128` parameter now uses 1,312 bytes and 4,361 cycles,
compared with 1,336 bytes and 4,378 cycles for the hand-written body. When a later
argument overwrites the source of a mutable generic record parameter, moving the
snapshot into the parameter uses 3,580 bytes and 12,036 and 9,118 cycles. The
hand-written snapshot uses 3,612 bytes and 12,253 and 9,335 cycles. The test
also checks the conditional update of an array field, preservation of the
caller's later assignment, and overflow on the selected update path.

The single-use straight-line helper previously used 78,392 bytes and required
53,773 cycles. Both large helper cases preserve assertion and overflow failures.
Scalar argument forwarding with intervening assignment now matches the
hand-written 1,256 bytes and 3,824 and 3,830 cycles. It previously used 1,264
bytes and 3,830 and 3,836 cycles.
The straight-line shared-loop wrappers previously used 4,300 bytes and
6,362 and 8,204 cycles. The conditional version used 4,536 bytes and 6,457,
8,299, and 6,661 cycles. In both cases the shared loop still has two machine
call sites, and the checks exercise skipped calls, assertion failure, and
overflow in the loop and its caller.

Compared with `772ef5dea`, a read-only record borrow drops from 1,380 bytes and
3,997 cycles to 1,168 bytes and 3,859 cycles. A witness-count wrapper drops
from 1,356 bytes and 4,890 cycles to 1,280 bytes and 4,838 cycles. Both now match
their hand-written equivalents.

A loop calling a checked branch uses 2,228 bytes of `.text` and 4,849, 5,329,
and 5,327 cycles across three accepted inputs. The hand-written loop uses
2,236 bytes and 4,854, 5,343, and 5,332 cycles. Both variants reject overflow,
underflow, and an incorrect expected value with the same exit codes.

An `InputView` capacity helper generates the hand-written 1,360-byte `.text`
section and takes 4,357 cycles. The build that retains the helper frame uses
1,424 bytes and 4,402 cycles. Both reject an invalid input coordinate with the
same runtime error.

A bounded witness size helper uses the same 2,016 bytes of `.text` and 5,467
cycles as its hand-written equivalent. A dynamic 64-bit read forwarded through
two helpers matches the hand-written 2,200 bytes and 6,195 cycles. Both versions
reject an out-of-range offset with the same error. The suite also executes
absolute and group witness reads through the same helper with distinct input
coordinates. A branch selecting between absolute and group coordinates uses
2,420 `.text` bytes and 5,483 and 5,500 cycles. Selecting between two absolute
indices uses 2,388 bytes and 5,475 and 5,472 cycles. Both match the hand-written
versions whether the helper reads the view or returns it to the caller. Wrong
expected bytes and out-of-range reads retain the same exit codes.

The baseline is `a655859e7`. Both builds use the locked dependencies, Rust
1.97.1, `ckb-testtool` 1.1.1 and `ckb-vm` 0.24.14. Run the two checkouts with
separate Cargo target directories.

```bash
git worktree add --detach ../CellScript-abstraction-baseline a655859e7
cp tests/zero_cost_abstractions.rs ../CellScript-abstraction-baseline/tests/
cp -R tests/zero_cost_abstractions ../CellScript-abstraction-baseline/tests/
(
    cd ../CellScript-abstraction-baseline
    CARGO_TARGET_DIR=target cargo test --locked -p cellscript --test zero_cost_abstractions \
        report_abstraction_measurements -- --exact --ignored --nocapture
)
CARGO_TARGET_DIR=target cargo test --locked -p cellscript --test zero_cost_abstractions -- --nocapture
```

### Semantic regression coverage

The semantic matrix checks the following boundaries on independently validated
ELFs executed in CKB-VM.

| Boundary | Evidence |
| --- | --- |
| Checked `u128` operations | Addition, subtraction, multiplication, division and remainder are compared with Rust checked arithmetic and hand-written CellScript. Inputs reach both limbs and test overflow, underflow, division by zero, wrong expected values and discarded results. Composed helpers also test overflow before division by zero and range checks after narrow count operations. |
| Value capture and control flow | The suite exercises reassignment between arguments, left operand capture, short-circuiting, both outcomes of a checked branch, zero and multiple loop iterations, and mutable scalar parameters. |
| Inline admission | Checked lowering records verify call erasure for local, exported, and imported functions, including generic specializations, read-only borrowed projections, and value snapshots of mutable records. |
| Transaction context | Witness count, conditional witness size, bounded witness parameters, and typed `InputView` parameters retain their runtime reads. The tests compare effect facts, exported interface hashes, successful cycles, assertion failures, and out-of-range failures. |
| Entry selection and pass controls | A Lock script executes with both the standard strategy and inlining disabled. The arithmetic and call-boundary cases also exercise dead-code elimination disabled and all optional passes disabled. |

```bash
cargo test --locked -p cellscript --test zero_cost_abstractions --test entry_selection
```

## Metadata inspection paths

Metadata built by the artifact pipeline describes its optimized IR. The Rust
`compile_metadata` API instead performs parsing, monomorphization, type/flow and
IR validation, then constructs metadata without the eight optional pass groups
or assembly/ELF emission. Optional-transformation parity with the artifact
pipeline is not implemented in this path. Inlining and unused-function
elimination currently leave different helper/function entries in the two
results; whole-metadata equality has not been established. Shared interface
and effect-fact claims require their own scoped cross-path checks.

The browser uses the metadata-only path and its bounded WASM summaries. That
output does not establish native ELF admission, runtime execution or complete
source equivalence. Inspect actual native artifacts separately when those
properties are required.

## Removed controls

The Rust compile/codegen options no longer have an `opt_level` field. The AST
optimizer no longer accepts a numeric level. The CLI rejects `-O`, `--opt`,
level aliases and the four-level `opt-report` command. Package build settings
reject unknown fields. Open-source admission requests no longer contain an
optimization selector and reject the retired fields.

Build plans and open/instance admission inputs advance to v2; cost evidence
and comparisons advance to v3. Old schema inputs are not accepted.
Build-plan selection, build JSON and cost-report provenance identify the
compilation strategy by name. Current evidence producers and validators do
not translate old numeric profiles. Historical release reports retain their
original measurements and are not evidence for this new strategy.

This is an intentional API and artifact change. There are no backward aliases.
Previously built ELF files, code hashes, frozen modules, build plans and cache
entries must not be treated as equivalent to rebuilt output. Rebuild and check
actual artifacts, then explicitly update any package or deployment identities
that should move. Cache generation v149 invalidates artifacts whose
source-to-memory or zero-scan byte-loop optimization could discard trapping
prefix operations; the earlier v135 correction covered source-to-source loops.
All three matchers now share non-trapping prefix admission. Keys distinguish
strategy identity and every diagnostic pass mask.

## Compiler diagnosis

`CompilerDiagnostics` is an internal Rust API, hidden from normal API docs and
absent from CLI, package and admission wire formats. Defaults enable all eight
optional pass groups. `without_optimizations()` disables them; `without(pass)`
isolates one group. These controls have no numeric level conversion and no
Serde deserializer. Each pass tests its own switch instead of inferring behavior
from a purported optimization grade.

An unoptimized diagnostic build is not a correctness oracle. Compare successful
execution, rejection behavior, independent artifact checks and resource costs.
Normal releases use the default strategy. Diagnostic output is an experiment
whose ELF identity remains distinct.

Rust host build settings such as Cargo's `opt-level = "z"` configure the compiler
binary or separate Rust contracts; they are not CellScript optimization levels
and remain intact.

## Validation

The focused strategy tests execute the standard strategy, all-pass suppression
and each single-pass suppression in CKB-VM. They compare success, failed checks
and overflow, and independently check every generated artifact. CLI regressions
reject removed controls, and request/configuration regressions reject retired
fields. Existing VM and checker regressions retain the standard/diagnostic
comparison and numeric resource ceilings.

The latest compiler library run passed 1096 tests. The five strategy tests,
including equal epoch fractions and branch rejection cases, passed. The 12
wide-value ABI cases and 12 bounded admission/mutation tests also passed.
A commit-gate run passed after the explicit-byte/resolver updates. The complete
checker integration suite passed all 212 tests against the unchanged
compiler/checker source. Its structural reference-mutation fixture explicitly
retains an otherwise unused helper under internal DeadCode diagnostics.
The source fingerprint was revalidated after completion. These checks do not
replace a complete clean-source backend receipt. All 254 CLI
regressions and strict compiler/checker clippy runs passed. The 47 frozen-interface
cases, four cost-corpus tests and seven multi-contract composition tests passed;
resource ceilings were not widened. See the
[historical retirement record](https://github.com/CellScript-Labs/CellScript/blob/f7a7a0f6458dec594f75bd0e2c8cd65fa914a1e2/docs/CELLSCRIPT_BYTE_BUFFER_RETIREMENT.md) and
[wide-value measurement](CELLSCRIPT_WIDE_VALUE_ARGUMENTS.md) for scoped evidence.
Those historical runs did not include complete CI or TAC. Current alpha.2
acceptance is recorded in the [alpha.2 backlog](releases/CELLSCRIPT_0_33_ALPHA_2_TODO.md).
No partial result constitutes backend integration or release acceptance.

The 212-test run preceded the final browser-summary boundary refinement and
shared trusted-call inventory extraction. After that refinement, the current
native library's 1096 tests, 8 external-delegation VM/checker tests, 254 CLI
tests, 30 WASM crate tests and 63 rebuilt-browser contract tests passed.
The browser artifact passed the former 600 KiB gzip limit. The maintainer's
October 28 budget update raises the current limit to 1500 KiB (1,536,000 bytes).
