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
position from global growth. The checked subtraction rejects inconsistent
outside values. The position uses Q64 growth, with an exact fractional
remainder per asset. Splitting the product by its high and low Q64 halves
keeps the intermediate products within `u128` under the existing liquidity
bound. Repeated realisation at the same checkpoint accrues zero new fees.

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
| Funding, authenticated ticks and position accounting | 10 | 67,264 | 1,709 | 549,486 |
| Zero-delta fee realisation | 9 | 38,056 | 1,507 | 290,372 |
| Funding with pool and position Cell data | 8 | 90,088 | 1,445 | 589,142 |

The independent artifact checker validates each ELF. The Cell-data run
checks accounting fields in a synthetic CKB transaction. The signed
[pool fixture](../concentrated-pool/README.md#reproduce) adds execution of
the deployed pool, position, owner and reserve scripts. Both application
Types read the same bound witness and the exact state and position Cells.
The pool verifies the roots and actual reserves. The position verifies
principal, fee accounting and the recipient. Each deployed Type has a
separately measured artifact budget.
