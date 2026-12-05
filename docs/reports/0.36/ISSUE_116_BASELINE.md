# Baseline execution costs for issue #116

The post-integration compiler baseline is `950ac985fccd59c0d08890101dd3509da6a48c5c` with a passing local backend gate. The 0.36 acceptance report includes 43 action harnesses, 17 Lock matrices and the stateful replay. The comparison uses Rust 1.97.1, LLVM MC and LLD 23.1.5, and the pinned CKB Script 1.1.0 group-verification cycle model. The existing harness cross-checks its decoded trace against the ordinary VM scheduler. [Historical measurement protocol](ZERO_COST_ABSTRACTION_EVIDENCE.md)

The six-case four-lane replay was repeated at historical revision `03f5be040c603dba4a582547feb5c9b60ad21b83` and at the post-integration baseline. Both reproduced the tracked JSON exactly with SHA-256 `4cae7f6ae200ed3fc615122bf56da93e126a417ca6b1ea68e94fe143ec83d1f1`. The inputs comprise 28 program paths and 12 malformed-witness paths across the CellScript and Rust formulations. The two ordinary CellScript ELFs for each case also passed production artifact checking and matched the expected statuses. [Raw four-lane measurements](zero-cost-rust-comparison.json)

## Residual machine costs

The native ELF profile measures from the compiled action's entry to its return or terminal exit. It excludes witness decoding and the terminating syscall. Direct frame memory counts instructions addressed from `sp` or `s0`. The other memory class includes addresses calculated separately. Collection phase costs use the innermost checked lowering range that contains the executed instruction.

| First successful abstract input | Kernel cycles | Direct frame memory cycles | Other memory cycles | Observed peak kernel stack |
| --- | ---: | ---: | ---: | ---: |
| Generic scalar forwarding | 29 | 16 | 0 | 1,200 B |
| Fixed-record forwarding | 36 | 22 | 0 | 1,216 B |
| Nested enum | 351 | 126 | 84 | 1,408 B |
| Borrow then mutate | 2,803 | 854 | 376 | 2,032 B |
| Scoped temporary collection | 2,014 | 632 | 236 | 2,240 B |
| Guarded wide join | 365 | 216 | 48 | 1,536 B |

The scalar example performs two parameter spills, two local reloads, and two save/restore pairs for linkage. Its 1,200-byte frame contains a 1,168-byte reservation for expression temporaries and runtime scratch. The borrowed collection spends 691 cycles in the checked resize region and 826 within two checked reads. The scoped collection spends 691 in resize and 413 in one read. These ranges include their executed guards and storage operations.

## Compact scalar leaf frames

The first variant reuses the scalar slot analysis to omit unused expression and runtime scratch regions. It requires a scalar-only body, a register-only parameter ABI and no retained calls, aggregate return buffer, automatic aggregate action checks or exact-read cache. Cells, collections, loans and unclassified operations retain the existing layout. The linkage words and general stack alignment checks continue to apply.

| Sample | Peak kernel stack before and after | Kernel cycles on all typed inputs |
| --- | ---: | --- |
| Generic scalar forwarding | 1,200 → 32 B | 29, 29, 22 |
| Fixed-record forwarding | 1,216 → 48 B | 36, 36, 29 |

Both samples remove 1,168 bytes of peak stack with identical executable code sizes and cycle counts. The checked native ELF identities change because their stack offsets and frame adjustments change. The frame regression compares success, assertion rejection and division rejection with both standard and diagnostic compilation. Its mutation check rebinds a larger machine prologue and requires independent rejection.

```sh
cargo test --locked -p cellscript --test stack_layout
cargo test --locked -p cellscript --test artifact_checker admission_hardening::compact_scalar_frame_rejects_a_rebound_prologue_adjustment -- --exact
```

## Arena allocation zeroing

The allocator rounds each nonempty payload to 16 bytes and places it after
a 32-byte record at an aligned cursor. Zeroing now makes one guarded
eight-byte store per iteration. The independent decoder checks that the
stack-relative base, arena cursor, record header and rounded extent make
every word aligned. It binds each store's checked address window to the
pointer advance, remaining-byte decrement and actual loop edge. It also
recognises the earlier byte-at-a-time store with its matching window and
one-byte stride. Any disagreement between the encoded store and the loop
updates rejects the artifact.

Allocation admission, observable capacity failures, copying during resize,
and retirement keep their checked ordering. Every byte of both the
requested payload and its rounding padding is still initialised.

| Matched abstract sample | Kernel cycles before and after | Peak kernel stack | Native lowering JSON |
| --- | ---: | ---: | ---: |
| Borrow then mutate, success | 2,803 → 2,367 | 2,032 B | 238,441 B |
| Borrow then mutate, assertion failure | 2,786 → 2,350 | 2,032 B | 238,441 B |
| Scoped collection, left success | 2,014 → 1,578 | 2,240 B | 222,710 B |
| Scoped collection, right success | 1,969 → 1,533 | 2,240 B | 222,710 B |
| Scoped collection, assertion failure | 1,999 → 1,563 | 2,240 B | 222,710 B |

The resize region drops from 691 to 255 cycles on these paths. The paired
ELF text sections and lowering record sizes are unchanged. The skipped
construction, division-before-bounds and empty-collection failure paths
retain their original cycles and statuses. The independent checker accepted
both native ELF generations and rejected a rebound store-width mutation,
stride changes and side entries into the zeroing loop.

```sh
cargo test --locked -p cellscript --lib codegen::value_arena::tests
cargo test --locked -p cellscript --test artifact_checker allocated_allocations_reject_rebound_budget_state_and_zeroing_mutations
```

## Business transaction replay

The same multi-asset transfer transactions were rebuilt and checked against
the independent model in both compilation strategies. All 24 transfer
observations and 35 selection, settlement and migration observations retained
their case IDs, group exits and frozen ceilings. The recorded deployment
identities were refreshed from the actual candidate artifacts.

| Arena transfer | Cycle scope | Before | After |
| --- | --- | ---: | ---: |
| 1 input, 1 output, valid | Complete transaction | 43,328 | 39,616 |
| 32 inputs, 32 outputs, valid | Complete transaction | 2,025,837 | 1,921,901 |
| 32 inputs, 32 outputs, duplicate output | Rejecting transfer group | 675,235 | 571,299 |

The transfer artifact remained 39,128 bytes with a 6,432-byte observed peak
stack. The separate authorization Lock had a 16-byte peak stack after frame
compaction, down from 1,184 bytes. The duplicate-output transfer group still
returned error 5. [Transfer resource workbook](../../../tests/fixtures/collection_transfer_resources.json)

The eight sorted-construction observations exercise maximum input size,
duplicate compaction, late disorder and precharged arena exhaustion. All
eight retain the modelled exit codes and original limits. The full valid
construction drops from 1,027,749 to 938,661 Type-group cycles. Late
disorder without precharge stays at 96,373 cycles, since it fails before
allocation. [Sorted-construction resource workbook](../../../tests/fixtures/sorted_collection_resources.json)

The compact authorization Lock changes the four-Script anchor's ELF and
the transaction identities that depend on it. The anchor, runtime-view
and committed-state replays retain their expected outcomes and measured
costs. The runtime-view and committed-state Type Script artifacts retain
their original identities.

Replaying the compact fixture Lock also updates 24 transaction identities
across the external-verifier, NFT capacity, Order/AMM and temporal fixtures.
The scenario outcomes and Type Script artifacts match the previous records.
The ordinary scalar control-flow fixture keeps its ELF size and checker
projections in both compilation profiles. The unoptimized empty-generic
fixture keeps its checked interface and records the new ELF hash.

## Host build and checker baseline

Both tool sets were built with Rust 1.97.1, host optimisation level 1,
debug information disabled, and separate Cargo output directories. The
package builds alternated baseline and candidate on the same logical CPU.
Each median uses three product-cache misses, six confirmed cache hits
and nine fresh checker processes per version. Cold runs start with an
empty package product cache. The host's filesystem cache can remain warm.

| Package | Cold build before and after | Warm build before and after | Independent checker before and after |
| --- | ---: | ---: | ---: |
| Generic scalar forwarding | 10.55 → 12.60 ms | 8.27 → 9.79 ms | 1.96 → 1.99 ms |
| Nested enum | 19.80 → 22.01 ms | 12.06 → 13.23 ms | 2.89 → 2.85 ms |
| Borrow then mutate | 40.46 → 43.09 ms | 34.47 → 35.85 ms | 7.86 → 7.76 ms |
| Scoped temporary collection | 43.73 → 46.47 ms | 34.78 → 36.47 ms | 8.00 → 7.93 ms |
| AMM pool package | 178.00 → 180.35 ms | 109.25 → 111.91 ms | 24.16 → 24.15 ms |

The first four checker rows each observed a 16,472 KiB median peak RSS in
both builds. The AMM row observed 23,252 → 23,108 KiB. The nested enum and
AMM samples emitted byte-identical ELFs and show build-time shifts within
the same range as the modified samples. The measurements establish a
host-side baseline for later comparison.

## Remaining opportunities

The scalar prologue and spills still account for much of the generic
sample's instruction budget. Register allocation across joins and calls
requires verification of live input locations, clobbers and restores.
The collection read path remains the largest marked region after the
allocation change. Reuse of checked bounds depends on proving the read's
owner, extent and validity after mutations and lexical loans. The
standalone induction experiment identifies the address and successor-edge
proof required for broader cursor promotion. [Induction follow-ups](ZERO_COST_BACKEND_FOLLOWUPS.md)
