# One manager across two pools

This public package implements a check-only extension for funded X→Y→Z
routes. One manager authenticates the pair. Each pool keeps its own full Type
identity, state and reserve lineage. The existing pool scripts and the shared
[two-pool route verifier](../route/README.md) enforce pricing, custody, the
intermediate Y transfer and the trader's signed bounds.

The hook caps growth of the X reserve in the first pool at 125 basis points
and growth of the Y reserve in the second at 250 basis points. Each cap uses
that reserve's own input balance. The hook covers exact-input and exact-output
routes and changes neither the pool fee nor the user's quoted amounts.

## Deployment and transaction

Select the `child` action for exact-child execution or the `receipt` action
for the Type receipt. Both actions use the same policy and encode the same
32-byte approval. Its preimage binds the genesis HeaderDep, funded route Lock
hash, amount mode, full manager Lock hash and manager input OutPoint. It also
binds each pool's full Type hash, spent state OutPoint, preceding book data
hash and succeeding book data hash, in route order.

The [controller package](../route-hook-controller/Cell.toml) selects the
matching Lock entry and pins the callback code hash, manager Lock hash and
genesis HeaderDep. Use the [Rust deployment helper](../../finance_client/route_hook.rs)
to supply these pins. Both controllers use the usual route roles at inputs
0–9 and outputs 0–10. The distinct manager signs an empty, untyped capacity
Cell at input 10 and receives change in the same shape at output 11. The
deployed callback is CellDep 0.

The exact child writes the approval through a pipe. It writes a zero hash
on policy denial, which the controller rejects. The Type variant writes the
approval into a Cell at output 12 under the exact receipt Type and manager
Lock. The Type independently verifies the policy and the controller verifies
all 32 bytes. The manager funds the receipt's occupied capacity from input
10 and can reclaim it under the manager Lock. The trader can unwrap the
funded intent using route mode 2 with the original authorizer signature,
including after a policy denial.

[Pinned-node reproduction and assurance commands](../../ckb-sdk-builder/README.md#one-manager-across-two-pools)
