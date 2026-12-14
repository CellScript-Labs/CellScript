# Scheduling CellScript actions

A resource declaration describes a Cell schema. Two uses of a schema can
refer to different Cells, and two different actions can spend the same Cell.
The compiler records the operations an action can perform. The transaction
resolver supplies the actual instances.

```cellscript
pub resource Pool has store, replace {
    reserve_a: u128,
    reserve_b: u128,
}
```

## Compiling a template

Only `Resource` declarations supply Cell templates. The native type
catalog and Molecule manifest use the string tags `Resource` and `Struct`.
The independent checker matches each name and kind to its typed
declaration. A claim uses a resource with a claim target. The retired
`Shared` and `Receipt` tags and the `shared_contention` field are invalid.
The browser summary reports the same two kinds without scheduler authority.

```sh
cellc scheduler-plan examples/amm_pool.cell --target-profile ckb
```

The JSON policy is `cellscript-scheduler-plan-v2`. Each action includes
`effects` (context reads, lifecycle operations and process operations),
runtime accesses with selector provenance, an estimated cycle count and
the witness ABI. The source-only report always has `conflicts: null`.
There is no transaction to compare at this stage.

| Admission | Interpretation |
| --- | --- |
| `serial-required` | A sequential hint or unresolved effects require a barrier. |
| `resolution-required` | The consumer must bind the transaction and check its complete access set. |

The metadata flag `serial_required` records the first case. A false value
grants no permission to run actions concurrently. A `parallel` hint cannot
override missing evidence, a process effect or a concrete conflict.
A `sequential` hint forces a barrier even for an empty action.

## Binding actual transactions

The [CKB adapter](../crates/cellscript-ckb-adapter/src/scheduler.rs)
exposes `scheduler::resolve` and `Schedule::compare`. Authenticate each
plan against the deployed artifact, verify the selected actions and supply
all executing actions for the transaction. The caller owns these checks.
Use the same authenticated identity policy for both transactions.

The adapter checks the reported action count and requires
`serial_required_actions` to list exactly the serial rows in declaration
order. A source plan must carry `conflicts: null`. An inconsistent
summary requires a barrier, even if the selected row asks for resolution.
A consistent summary can list serial actions that the transaction never
calls. Those entries impose no barrier on the selected actions.

1. Resolve each static role at its original source and index. The adapter
   checks lifecycle requirements against EffectFacts and the transaction.
   It accepts implicit whole-Cell `LOAD_CELL` records with a binding and
   a single static index in `provenance.index`. A second index at the
   access level or an incomplete range requires serial execution.
   A group-relative index, unknown operation, dynamic selector, incomplete
   role, unexpanded dependency group or unsupported plan requires a barrier.
2. Include every spent input and created output as a write, including
   funding and change. For an output use its creating raw transaction hash
   and output index. Include direct CellDeps as reads.
3. For every Cell, resolve all application identities under their protocol
   namespace. A persistent Pool ID can connect different OutPoints.
   Explicitly choose `OutPointOnly` for Cells with no application aliases.
   Return `None` if identity evidence is unavailable. A schema name, type
   layout hash or source binding name cannot establish instance identity.
4. Coalesce duplicate keys with writes taking precedence. A common key
   conflicts when either side writes. Two schedules for the same raw
   transaction also conflict. Check the raw hash returned by `tx_hash()`
   before using a schedule. Recompute after a transaction or binding change.

| Pair, with all other keys disjoint | Decision |
| --- | --- |
| Update the same Pool | Conflict |
| Update different Pools with distinct logical IDs | Disjoint |
| Read the same Pool through CellDep | Disjoint |
| Spend a Cell that the other transaction reads | Conflict |
| Spend the same ordinary Token Cell | Conflict |
| Consume an output produced by the other transaction | Conflict |
| Different OutPoints with the same logical ID and a write | Conflict |
| Missing identity or an unknown selector | SerialRequired |

A disjoint result covers access conflicts under the supplied bindings.
Liveness, script authorization, tx-pool admission, consensus and finality
remain independent checks. See the [Myelin handoff](CELLSCRIPT_MYELIN_HANDOFF.md).

## Witness and migration

The current ABI is `cellscript-scheduler-facts-molecule-v3`. The seven
Molecule table fields in order are magic `0xCE11` (little-endian u16),
version byte 3, a byte vector of canonical structured EffectFacts JSON,
the barrier byte, estimated cycles (u64), access count (u32) and a fixvec
of 38-byte rows. A row carries operation and source bytes, a little-endian
u32 slot and the 32-byte binding digest for audit. The public
`ActionMetadata::scheduler_witness_bytes` method checks the entire encoding
against the action. An independently authenticated plan is still required.

Remove the v15 contention clause or use the [offline reader](../tools/authoring-migration/README.md).
Recompile packages and regenerate sidecars. Interface v9 drops the
type-level contention field. Old source, action fields, plans and witness
bytes have no fallback. See [migration evidence](reports/0.40/SCHEDULER_INSTANCES.md).
