# Extension charges and rebates

A governed constant-product pool can opt into a separate extension treasury
at genesis. The deployment pins the full extension authority Lock hash and
the maximum charge and rebate in units of the asset sold. The pool's Type ID
binds one ExtensionState and two custody Cells to that pool. The rate
governor, protocol beneficiary and extension authority have distinct roles.
The extension authority signs each opted-in swap, including a zero adjustment.
It can fund or withdraw the extension vaults in a separate transaction.
[Protocol treasury](../protocol-fees/README.md)

## Settlement

Let `g` be the gross input required by the existing curve and `P` the
protocol's share of the trading fee. The pool credits `g − P` to the sold
reserve, the protocol vault receives `P`, and the pool pays the same bought
amount as its base quote. The sold side of the trader's wallet changes by
`−g − charge + rebate`. The corresponding extension vault changes by
`charge − rebate`, and the other extension vault keeps its balance. The LP
fee and LP share supply follow the underlying pool's existing rules.

The wallet must fund `g + charge` before any rebate and its separate signed
aggregate debit cap must cover that amount. The original swap limits on gross
input and bought output still apply. A rebate can draw only from the actual
prior balance of the sold-asset extension vault. A native vault measures
principal in shannons above occupied capacity. A typed vault preserves its
capacity and measures the exact admitted asset. The Type authenticates both
prior vaults by their sibling OutPoints and commits the next pair. Funding and
withdrawal settle exact transfers with the authority's wallet and leave the
pool, FeeState and protocol vault OutPoints live.

## Transaction interface

| Transition | Extension roles |
| --- | --- |
| Genesis | Append state and empty vaults A/B at outputs 12–14 of the 15-output deployment |
| Swap | Spend and recreate state and vaults A/B at 10–12, with the authority funding input and change at 13 |
| Fund or withdraw | Input 0 is authority funding, inputs 1–3 are state and vaults A/B, and inputs 4–5 are authority assets A/B. Outputs 0–2 continue state and vaults, 3–4 return authority assets and 5 returns change |

The 32-byte `CSEXT1\0\0` payload lives in `WitnessArgs.output_type` at swap
input 10. After the eight-byte magic, three little-endian `u64` words encode
the tag, magnitude and aggregate debit cap. Tag 0 requires zero magnitude.
Tags 1 and 2 represent a positive charge and rebate, respectively. The
deployment bounds each nonzero magnitude in the sold asset's units.
`constant_product_extension_settlement` encodes this field from the base gross
quote, the wallet cap and the requested adjustment.
[Rust codec](../../finance_client/swap_fees.rs)

The continuing ExtensionState hashes the prior pool and extension OutPoints,
the prior ExtensionState data, the next PoolState data, and the exact three
pool-entry, gross-input and adjustment payloads. Both signing Locks therefore
commit to the witnesses through the raw transaction's successor data. LP
deposit and redemption use their existing wallet entries without spending
the extension Cells.

## Evidence

The signed CKB-VM fixture runs the same extension verifier with the child
callback and State Type rate routes. It gives both routes the same authorities,
balances, caps, rates, layouts and independent BigInt pricing model. The
returned adjustment has one shared settlement path. A child-produced
adjustment and a Type-produced adjustment require their own matched evaluation.
[Fixture](../../../tests/support/finance_extension_fees.rs)

```sh
cargo test --locked -p cellscript --test finance_protocol signed_extension_charges_and_rebates_preserve_lp_and_protocol_accounting -- --nocapture
```

[Offline deployment](../../ckb-sdk-builder/README.md#build-a-governed-fee-deployment)
[Pinned-node lifecycle](../../ckb-sdk-builder/README.md#extension-charges-and-rebates-on-the-pinned-node)
