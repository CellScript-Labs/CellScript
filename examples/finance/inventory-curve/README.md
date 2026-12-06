# Linear inventory pricing

`finance_inventory_curve` is an ordinary CellScript pricing library. Asset A
pays for discrete units of asset B. The deployment supplies total inventory
`I`, the first unit price `p` and the per-unit increment `d`. At `n` units
sold, the admitted snapshot holds `I − n` units of B and
`C(n) = p × n + d × n × (n − 1) / 2` units of A. A buy takes the
difference between the successor and predecessor cumulative costs. A sell
reverses that movement.

`quote_inventory` admits positive inventory and first price, and caps all
three parameters and the fully sold cumulative value at `10^12`. The
intermediate cubic product fits in `u128`. Buyers with an exact-input cap
use a bounded search for the greatest affordable inventory change.
Exact-output sellers use a bounded search for an exact cumulative payout.
A requested payout between two affordable inventory steps rejects. Both
searches take at most 40 iterations over the admitted inventory.

| Mode | Specified amount | Limit |
| --- | --- | --- |
| 1 | A maximum wallet debit | Minimum B received |
| 2 | B maximum wallet debit | Minimum A received |
| 10 | Exact B received | Maximum A wallet debit |
| 11 | Exact A received | Maximum B wallet debit |

An accepted quote returns the new snapshot, the amount entering the curve,
the exact output, the upfront wallet debit, separate rebate credit, LP and
protocol fees, and the unused cap. The actual upfront debit is the smallest
gross amount that funds the curve and pays the extension charge. If the
curve input is `q`, retained basis points are `r`, and the charge is `e`,
the debit is `ceil(q × 10,000 / r) + e`. The whole fee is the gross input
before the extension charge minus `q`. The protocol share rounds down
from that fee, and LPs receive its remainder. The quote evaluates the
user's upfront budget before applying any rebate. A rejected quote carries a false
acceptance flag and zero amounts.

The caller supplies the effective fee rate and the permitted adjustment.
Transaction authentication, live inventory backing and extension vault
solvency belong to the settlement scripts.
[Alternate-curve settlement](../inventory-settlement/README.md) · [Constant-product extension custody](../extension-fees/README.md)

## Evidence

The Rust client and the linked CellScript action each compare the curve
against explicit per-unit summation in both directions and amount modes.
The CKB-VM fixture also checks maximum inventory, indivisible reverse
payouts, fee allocation, prepaid caps, rebates, inconsistent snapshots
and modified result fields. It verifies the RISC-V artifacts with the
independent checker before running the vectors.

```sh
cargo test --locked -p cellscript --test finance_inventory_curve -- --nocapture
```

[Rust client](../../finance_client/inventory_curve.rs) · [Vector fixture](../../../tests/finance_inventory_curve.rs)
