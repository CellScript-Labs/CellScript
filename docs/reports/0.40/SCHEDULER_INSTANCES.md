# Instance scheduling migration

## Compiler comparison

The control is `a8f085f596d1e89c4434d5e16d873b8326a66ea2` (authoring v15).
The candidate selects authoring v16, metadata 81, typed semantics v18,
package interface v9 and the CKB profile. Each pair uses the same file
contents apart from removing the resource contention clause. The small
control below and the three example modules produced identical ELF bytes
within each pair. All 18 actions retained their names, structured effects,
runtime access records and estimated cycles. Each candidate passed
`cellc verify-artifact`. This compares emitted bytes and estimates.
It does not measure execution time or establish production readiness.

| Module | Actions | v15 marked serial | v16 serial required | v16 needs resolution |
| --- | ---: | ---: | ---: | ---: |
| schedule | 5 | 4 | 1 | 4 |
| amm_pool | 4 | 4 | 0 | 4 |
| token | 4 | 0 | 0 | 4 |
| vesting | 5 | 3 | 1 | 4 |

The vesting grant contains additional expression and header accesses and
stays conservative. All four AMM actions still require concrete resolution.
Removing the former serial flag does not authorize execution.

## Reproduction

Use the five-action source in
[`cellc_scheduler_plan_checks_resolved_transaction_instances`](../../../tests/cli/packages.rs).
For the v15 control only, insert `contention(shared)` immediately after
the capability list of Pool. Use the examples from each revision.
In separate output directories compile each file and compare the pairs.

```sh
cellc schedule.cell --target riscv64-elf --target-profile ckb -o schedule.elf
cellc verify-artifact schedule.elf
cellc scheduler-plan schedule.cell --target-profile ckb
cargo test --locked -p cellscript --test cli cellc_scheduler_plan -- --test-threads=1
```

| Action | v15 outcome | Current consumer decision |
| --- | --- | --- |
| spend | Global barrier | Same Pool conflicts, two disjoint Pools may proceed |
| read_pool | Global barrier | Two reads can share a dependency when funding inputs differ |
| pay | Parallel candidate | The same Token input conflicts |
| hinted | Global barrier | A parallel hint cannot override a shared input |
| barrier | Global barrier | Explicit barrier retained |

The regression uses complete CKB transaction views with funding inputs,
outputs and dependencies. It tests distinct OutPoints sharing a logical
identity, producer/consumer overlap, stale ABI versions, incomplete
EffectFacts bindings and missing identity evidence. An unresolved case
forces serial execution. The scheduler consumes no type hash as a conflict
key. See the [wire contract](../../CELLSCRIPT_SCHEDULER_HINTS.md) and
[external adoption boundary](../../CELLSCRIPT_MYELIN_HANDOFF.md).

## Source and consumer checks

The standalone migration readers converted a two-package graph from v14
and from v15. Each converted graph passed frozen checks, and repeating
conversion produced identical files. The native identity fixtures retained
their source and ELF digests. Public-interface, typed-semantic and checked
projection hashes changed with their versioned contracts. The four affected
example locks changed only their source hashes.

Registry validates interface v9 and rejects a retired contention field even
when false. Myelin requires a coordinated pin before consuming these plans.
The [website provenance generator](https://github.com/CellScript-Labs/cellscript-website/tree/d83d67205219c28baf80668a11eaf3540e8265c6)
reads action EffectFacts and omits the retired flag. The browser summary
does not authorize parallel execution. Consumers still need resolved
transaction evidence and must serialize unresolved cases.

## Myelin reader check

The five-action fixture above exposed a disagreement in the CellScript
CKB adapter. Adding `spend` to `serial_required_actions` while leaving
its individual admission unchanged gave `Disjoint` for two different
inputs. The [adapter](../../../crates/cellscript-ckb-adapter/src/scheduler.rs)
now returns `SerialRequired` for that plan. The unmodified fixture still
permits disjoint inputs with independent identities. Its unselected
`barrier` action has no effect on that pair.

The CLI test compares the emitted sidecar with the ELF metadata and
the [handoff contract](../../../integrations/myelin/cellscript-handoff-contract.json).
It checks each action's effects, accesses, witness ABI and admission.
The negative cases include omitted and duplicate barriers, an incorrect
action count, a retired flat index alongside the current selector and
changed whole-Cell range descriptors.

In a separate checkout of Myelin `199f8dcc16fff906977fa72744f306c5ffdda902`,
the optional `integrations/cellscript` workspace passed its five adapter
tests on Rust 1.92.0. Its lock still requires metadata 72. To check the
reader separately, the experiment used the verified ELF and unmodified
metadata 82 from [26e10420](https://github.com/CellScript-Labs/CellScript/commit/26e10420668a6bcc2bee9643d41eee0b70e41510).
The test populated the public `CompiledArtifact` with the observed file
paths, BLAKE3 digests, schema versions, profile and compiler identity,
then called `scheduler_template` for each action. The combined module
stopped on the first missing top-level access index. Recompiling each
action separately with both resource declarations and its original hint
isolated the following results.

| Actions | Myelin decoding result |
| --- | --- |
| `spend`, `read_pool`, `pay`, `hinted` | Missing `index` |
| `barrier` | Missing `effect_class` |

The reader produced no plan. This check did not install a compiler,
change the Myelin lock or exercise a Myelin scheduler with a new pin.

## Record kind checks

Native and browser metadata now take their record kind from
`IrTypeKind`. The Rust public metadata fields use that enum. JSON keeps
the two existing string values. The fixed and nested Cell builders and
the template generator select resources only.

The [native cases](../../../tests/edition_contract.rs) reject retired
tags and object-shaped variants in both the type catalog and Molecule
manifest. The [independent cases](../../../tests/artifact_checker/runtime_provenance.rs)
change one or both copies of a resource tag and rebind the outer
sidecars. A matching pair of `Struct` labels must still fail against
the typed resource. The [builder cases](../../../tests/fixed_cell_builder.rs)
exercise metadata-only SDK generation. These checks cover declaration
identity. Transaction scheduling still needs resolved instance accesses.

At `1cc0aca7` the edition and fixed builder suites passed eleven tests.
The explicit fixture exporter stayed disabled. The independent check
`checked_record_kinds_survive_sidecar_rebinding` passed in the 337-case
artifact checker suite.
