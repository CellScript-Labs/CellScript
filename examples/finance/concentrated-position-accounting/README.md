# Concentrated position accounting

This library composes the [range math](../concentrated-math/README.md)
and [paired tick proof](../concentrated-tick-index/README.md#range-liquidity-changes)
packages for [FIN-14](https://github.com/CellScript-Labs/CellScript/issues/64).
It checks one position's principal and fees against the same tick states
used to change its liquidity.

| Operation | Liquidity and principal | Fee checkpoints and inventory |
| --- | --- | --- |
| Increase | Add the verified delta and round both principal deposits up | Accrue at the old size, then checkpoint the new liquidity |
| Decrease | Subtract the verified delta and round both principal withdrawals down | Accrue at the old size before changing it |
| Full withdrawal | Subtract all position liquidity and clear boundaries when their gross liquidity reaches zero | Preserve outstanding fees and fractional carry |
| Realisation | Authenticate both leaves against one root and require zero principal and price fields | Pay up to the accrued amount and retain any unpaid balance and fractional carry |
| Reopen a zero-size position | Fund principal for the new liquidity | Read the new leaves' inside growth without applying earlier growth to the new liquidity |

For each asset, inside growth subtracts the portions below and above the
position from global growth. The verifier bounds each outside value by the
checked global counter. Boundaries initialized at different global values
can yield a negative inside checkpoint, so the position stores the Q64
checkpoint modulo `2^128`. While a funded position keeps both leaves live,
crossing keeps inside growth continuous and accrual increases it by at most
the increase in the global counter. The modular difference recovers this
nonnegative increment and the verifier rejects a difference larger than
the committed global growth. The position carries an exact fractional
remainder per asset. Splitting the product by its high and low Q64 halves
keeps the intermediate products within `u128` under the existing liquidity
bound. Repeated realisation at the same checkpoint accrues zero new fees.
Collecting from a position whose liquidity is already zero preserves
its checkpoint and fractional carry. Reopening establishes the new
checkpoint separately from collection.

Funding checks the Q32 price against the current tick interval. A downward
crossing at the interval's upper boundary can retain the preceding active
tick. The range proof independently binds the price range, active liquidity
change and successor root. `check_position_inventory` compares principal
and fee inventory separately. Fee collection reduces only the position-fee
inventory while principal moves in the selected direction.

## Verification

```sh
cargo test --locked -p cellscript --test finance_concentrated_tick_index -- --nocapture
```

The VM fixture uses the Rust principal model and its BigInt-checked fee
account, along with independent full-tree recomputation of both tick
paths. The Cell-data entry reads the old and new pool and position
records from a synthetic transaction. It binds the pool identity, spacing,
price, current tick, active liquidity, fee growth and roots to those
records before reconciling principal and fee inventory. Cases that change
one field in the successor Cell exercise the VM data readers with the
original witness.

| Entry | VM cases | ELF bytes | Witness payload bytes | Max successful cycles |
| --- | ---: | ---: | ---: | ---: |
| Funding, authenticated ticks and position accounting | 11 | 68,816 | 1,709 | 551,849 |
| Zero-delta fee realisation | 10 | 39,488 | 1,507 | 292,789 |
| Funding with pool and position Cell data | 8 | 91,640 | 1,445 | 591,505 |

The independent artifact checker validates each ELF. The Cell-data run
checks accounting fields in a synthetic CKB transaction. The signed
[pool fixture](../concentrated-pool/README.md#reproduce) adds execution of
the deployed pool, position, owner and reserve scripts. Both application
Types read the same bound witness and the exact state and position Cells.
The pool verifies the roots and actual reserves. The position verifies
principal, fee accounting and the recipient. Each deployed Type has a
separately measured artifact budget.
