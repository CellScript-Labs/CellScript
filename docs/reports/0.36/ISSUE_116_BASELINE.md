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
