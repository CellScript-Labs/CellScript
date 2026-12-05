# Concentrated liquidity position

This Type Script validates independently owned positions, funding changes and fee settlement in the
[concentrated pool](../concentrated-pool/README.md) for
[FIN-14](https://github.com/CellScript-Labs/CellScript/issues/64).
The pool accepts the position Type at its exact pinned deployment
hash. Both scripts use the same authored pool layout.

The first position follows the pool and two reserves in the
transaction outputs. Its 176-byte state records the full pool Type and
owner Lock hashes, lower and upper indices, liquidity, fee checkpoints,
fees owed and fractional carry. The initial fee fields are zero. The
new position and an actual additional transaction input share the owner
Lock. The owner Lock's signature rule applies to that input.

The Type arguments commit the CKB BLAKE2b-256 digest of this ordered
preimage. Integer fields use little-endian encoding. Each opening spends
a different pool OutPoint, which supplies the uniqueness component for
positions with the same owner and range.

| Field | Width in bytes |
| --- | ---: |
| Full pool Type hash | 32 |
| Full owner Lock hash | 32 |
| Lower and upper tick indices | 8 each |
| Spent pool OutPoint transaction hash | 32 |
| Spent pool OutPoint index | 4 |

The position Type binds both pool Cells, a changed tick root, the exact
position output coordinate and the rounded principal change. The first
opening into a pristine tree derives both initialized leaves in the pool
verifier. Later openings supply the paired tick update against the actual
predecessor and successor roots. The initial fee checkpoint is the current
inside growth after the new boundaries are applied. The fee balance and
fractional carry start at zero. An idle donation cannot mint a position.

For settlement the transaction spends the position immediately after the pool
and its two reserve inputs. The continuing position occupies the same relative
output position. Its complete Type, owner Lock, pool hash and range are preserved.
The owner Lock runs on the spent position. The pool authenticates the tick
openings and reconciles both actual reserves. The position Type reads the
same pool-input witness, computes the principal and fee balances, preserves
the Q64 carry and matches any payment to an output bearing the owner's Lock
and the exact asset Type.

An increase rounds the amount funded up. A decrease rounds the amount
withdrawn down and pays the owner from principal. Both accrue fees at the
previous liquidity and leave fee collection to the zero-delta operation.
Withdrawing all liquidity retains the position Cell and its fee account.
It clears each boundary whose gross liquidity reaches zero. Reopening this
same position derives the new checkpoint from the new boundary leaves.

The signed VM fixture creates an empty pool, opens the first range and
spends the resulting active pool in two subsequent donations. It then realises
and collects the fees in separate signed transactions. Its funding sequence
increases, decreases, withdraws all liquidity and reopens the same position. The
[pinned node fixture](../../ckb-sdk-builder/README.md#concentrated-pool-node-fixture)
uses the generated entry codecs and SDK materialization for a combined
realisation and collection, followed by the same four funding operations.
Separate VM coverage opens identical, overlapping and disjoint positions
and settles the independently modelled fees. The node fixture also opens a
second position at the identical range with a different owner after an
earlier donation. Ownership transfer and disposal of the position Cell
remain future transaction paths.
