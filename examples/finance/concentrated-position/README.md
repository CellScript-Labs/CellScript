# Concentrated liquidity position

This Type Script validates independently owned positions, funding changes, fee settlement, transfers and closure in the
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

## Ownership and capacity

| Operation | Position group | Entry coordinates | Result |
| --- | --- | --- | --- |
| Open | Zero inputs and one output | Pool input and pool output | A new identity and inside fee checkpoint |
| Fund or collect | One input and one output with the same Lock | Pool input and pool output | The same position Type and owner with verified balances |
| Transfer | One input and one output with a changed Lock | Position input and position output | The original Type and capacity with the recipient's Lock and owner field |
| Close | One input and zero outputs | Position input and untyped refund output at the same global index | The current owner receives the position's full capacity |

The spent position's Lock authorizes transfer and closure. A transfer
preserves the pool, range, liquidity, fee checkpoints, whole fees owed and
fractional carry byte for byte. It can run without spending a pool Cell.
The recipient can use the continuing position in a later principal or fee
transaction with the pool.

Closure requires zero liquidity and zero whole fees owed. A retired
position can collect outstanding whole fees before closure, including when
both boundaries have become empty. The owner gives up the remaining
fraction of a token unit on closure. The pool's balances are unaffected.
The refund has empty data and no Type, and its Lock matches the current
owner. Matching the refund's global output index to the spent position's
global input index gives each closure a separate refund. The fixture
pays its transaction fee from a separate wallet input.

## Execution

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
earlier donation. A subsequent lifecycle transfers a funded position,
collects the transferred entitlement and closes the position while a
second position remains live. The separate CKB-VM lifecycle also collects
fees after the pool's entire tick tree becomes empty before closing.

## Ordered multi-pool funding

Deploy `verify_ordered` when the pool supports mode 75. Its ordinary
Position transitions use the same rules as `verify`. A mode-75 funding
transition consumes one live Position and creates its successor with
the same complete Type, owner Lock, capacity, pool and range. The entry
reads the signed lane and authenticates the actual peer receipt against
the spent pool's deployment. The receipt checks each ordered principal
posting, the paired tick proof and the exact final Position balance.
[Ordered funding ledger](../concentrated-swap/README.md#position-funding-in-the-multi-pool-ledger)
