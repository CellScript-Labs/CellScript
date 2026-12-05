# CellScript abstraction cost evidence

The optimisation series erases eligible helper calls, scalar forwarding, fixed
record storage, and intermediate enum values. Coverage includes resolved
generic and imported functions, lexical collection borrows, conditional
resource lifetimes, and repeated wide operations. The evidence applies to the
documented lowering rules and measured programs.

## Matched Rust and CellScript comparison

Each case has four versions. CellScript and Rust each have an explicit
implementation and an implementation that uses the selected abstraction. The
four versions use the same witness bytes and CKB-VM entry wrapper. The source
implementations agree on result checks, overflow, division by zero, bounds
failure, and early exits wherever those behaviours occur.

The comparison ran 28 program inputs and 12 malformed-witness inputs on CKB
Script 1.1.0. Every lane agreed with its expected status. The ordinary
CellScript ELF for each formulation also passed independent production
verification and matched the same outcomes.

The measured compiler revision is `03f5be040`. Rust used rustc 1.97.1 and
`riscv64imac-unknown-none-elf` with size optimisation, panic abort, and compressed
and atomic instructions disabled. Both languages used the same LLVM MC and LLD
23.1.5 entry wrapper and section layout. The trace counts kernel instructions
from entry until control returns to the wrapper or terminates. The terminating
exit syscall is excluded from the kernel count. Peak stack use is the largest
drop in the stack pointer from the kernel entry, including active callees.

Positive deltas add cost. Ranges span all valid witness shapes, including
execution paths that return a failure status.

| Case | CellScript kernel cycle delta | Rust kernel cycle delta | CellScript kernel bytes explicit → abstract | CellScript peak stack bytes explicit → abstract |
| --- | ---: | ---: | ---: | ---: |
| Generic scalar forwarding | 0 | 0 | 68 → 68 | 1200 → 1200 |
| Fixed-record forwarding and projection | 0 | 0 | 84 → 84 | 1216 → 1216 |
| Nested enum choice across two matches | −22 to 0 | +3 to +33 | 1184 → 1136 | 1456 → 1408 |
| Borrow followed by collection mutation | +4 | 0 | 4352 → 4360 | 2016 → 2032 |
| Temporary collection inside a choice | −4 to +4 | −3 to 0 | 3680 → 3680 | 2096 → 2240 |
| Guarded wide-value join followed by checked helpers | 0 | 0 | 1096 → 1096 | 1536 → 1536 |

The [raw measurements](zero-cost-rust-comparison.json) include the absolute
cycle counts, kernel and ELF text sizes, stack peaks, and statuses for each
input. The Rust collection cases use fixed-capacity local arrays. The CellScript
cases use the bounded collection runtime. Their within-language deltas isolate
the measured abstraction change. Their absolute difference includes the
respective storage and validation implementations.

## Compiler regression evidence

- The [abstraction suite](../../../tests/zero_cost_abstractions.rs) checks
  source outcomes and measured cost. Its
  [composition cases](../../../tests/zero_cost_abstractions/semantics.rs)
  exercise nested choices, captured snapshots, bounds, overflow, lexical
  borrows, early exits, and checker-budget limits.
- The [array range regression](../../../tests/artifact_checker/array_index_range.rs)
  binds removed bounds checks to the actual unsigned machine edges and to the
  witness pointer and length spilled in the prologue. The regression rejects
  replacements of the length slot, the incoming word, the index, or the
  element address calculation.
- The [witness ABI suite](../../../tests/entry_witness_abi.rs) checks wide
  constant arithmetic at carry and borrow boundaries, including earlier
  division failures. The production witness path retains the existing
  argument ABI.

The shared helper loop also covers positive, constant strides through a fixed
`u128` witness array. In the two six-call regressions at `dd010a69f`, strides
of two and three reduce the executable section from 2,312 to 1,300 bytes and
save 180 CKB-VM cycles on each successful input. The lowering records drop
from about 87 KB to 58 KB, and the maximum frame is 5,376 bytes in both
versions. The tests include a run ending at the final array element, a regular
subsequence within a mixed order, and an overflow after several loop steps.

The six-call fixed-index case reads the shared element before entering the
loop. Compared with `dd010a69f` on the same native ELF entry and witness bytes,
the high-limb success path falls from 6,102 to 5,854 CKB-VM cycles, and the
executable section falls from 2,312 to 1,296 bytes. Both builds passed the
standalone checker. Seven executions agreed on their exit codes, including a
late overflow, a failed assertion, and short and overlong witnesses.

Two immutable wide witness arrays can share a loop when their index sequences
have equal positive strides and different starts. The first varying argument
uses the loop index directly. The compiler adds or subtracts a constant offset
for the other argument and retains its ordinary bounds check. Unequal strides
keep the original straight-line lowering.

The six-call sample with `salts[0..6]` and `masks[2..8]` reduces the executable
section from 2,776 to 1,432 bytes and the lowering record from 102,502 to
62,936 bytes relative to `d7e803914`. Both successful inputs fall from 9,334
to 9,144 CKB-VM cycles. A four-call sample with stride two and an offset of
one takes 8,918 cycles and 1,432 executable bytes, compared with 9,008 cycles
and 2,200 bytes for the handwritten case. The standalone checker accepted the
ELFs. The regression also exercises negative offsets, unequal strides,
assertion failure, overflow on the final call, and truncated witnesses.

The tracked comparison records measured samples and scoped compiler
guarantees. The two collection cases still have residual cost on some paths.
The wider loop composition and backend opportunities are recorded in
[the follow-up report](ZERO_COST_BACKEND_FOLLOWUPS.md).
