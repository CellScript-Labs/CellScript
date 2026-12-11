# Work Order Recipe

A maintenance order at revision zero holds ten unassigned work units.
One signed transaction advances the revision, writes a shared
`AssignmentSummary`, and creates two assignment Cells for `[0, 4)` and
`[4, 10)`. The Work Order and Assignment Type groups each read the same
summary. The summary producer executes in its own Type group.

The fixture uses ordinary CellScript Actions, the existing Recipe planner
and ProtocolBundle materializer, and the pinned node and wallet harness.
The SDK records a separate CKB-VM execution of the exact signed settlement
using the inputs and code dependencies observed from the node.

Build the tools and run both assurance modes with the same binaries and
fresh run directories. Use the CKB source and binary selected by the
repository's [acceptance pin](../../scripts/ckb_acceptance_pin.json).

```bash
cargo build --locked -p cellscript --bin cellc
cargo build --locked -p cellscript-tools --bin cellscript-tools
cargo build --locked -p cellscript-ckb-sdk-builder-example --example finance_node

for mode in compiled independent; do
  target/debug/examples/finance_node --lane work-order-recipe \
    --ckb-repo /absolute/path/to/pinned-ckb-source \
    --ckb-bin /absolute/path/to/pinned-ckb \
    --cellc "$PWD/target/debug/cellc" \
    --artifact-assurance "$mode" \
    --run-dir "target/work-order/$mode"
done

target/debug/cellscript-tools check-work-order-recipe-assurance \
  target/work-order/compiled target/work-order/independent \
  --cellc target/debug/cellc
```

The checker compares the signed settlement across modes, checks the
workload ledger and the actual live Cell bytes, replays Developer's frozen
ProtocolBundle, and independently verifies the three deployed ELFs.
Planning cases include a missing child, contradictory capacity claims,
overlapping ranges, an exceeded unit ceiling, and an opaque quantity.
