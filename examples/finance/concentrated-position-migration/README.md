# Concentrated Position migration command

The command pins two existing pool Type hashes, two existing Position Type
hashes, the owner Lock hash and the exact Type ID of an immutable permit
on a named genesis domain. Pool assets use the same canonical order.
The SDK quotes withdrawal from the source range, an explicitly selected
destination swap or skip, and funding of the destination range. The
destination deposit uses the withdrawn principal and swap proceeds. The
quote returns both funding proofs, both final roots, the swap tape when
selected and the remaining assets. Each pool advances one revision.

The source Position continues with reduced liquidity and its accrued fees
and fractional carry. A full withdrawal leaves a zero-liquidity Position
that retains its fee claim. The destination keeps its own fee state and
accrues against its own ticks. Each position retains its identity.

## Command bytes

The 352-byte `CSPR-V01` command is a fixed-layout CellScript record.
Unsigned integers use little-endian encoding. The quote validates both
roots against their exact pool identities and checks minimum withdrawal,
maximum deposit, available proceeds, and the selected swap's amount and
price limits. A failed selected swap rejects the quote.

| Offset | Bytes | Contents |
| --- | ---: | --- |
| 0 | 8 | `CSPR-V01` |
| 8 | 224 | Genesis, source pool, destination pool, source Position, destination Position, owner Lock and permit Type hashes |
| 232 | 24 | CellDep index, source liquidity removed and destination liquidity added |
| 256 | 32 | Minimum A/B withdrawal and maximum A/B deposit |
| 288 | 16 | Maximum fee and capacity debit in shannons |
| 304 | 32 | Swap mode, specified amount, amount limit and maximum step count |
| 336 | 16 | Swap price limit |

Mode 0 selects skip and sets the other swap fields to zero. Modes 1
and 2 select exact input in the A-to-B and B-to-A directions. Modes 3
and 4 select exact output in those directions. The destination's
immutable pool key supplies the fee basis points. Fee and capacity
limits remain command fields for the transaction builder and eventual
on-chain settlement checks.

## Immutable permit

A 168-byte permit contains `CSPP-V01`, the genesis digest and the four
ordered pool and Position Type hashes. The consumer passes the exact
permit Type hash, genesis digest, and immutable Lock code hash from its
own deployment. The command supplies a CellDep coordinate. The CellScript
library checks the Cell's exact Type ID, Lock code and data commitment.
Binding the full Type hash of a Data2 pool or Position also commits its
executable code hash and arguments.

The CKB-VM fixture publishes the permit and an identical payload under
a different native Type ID. It exercises the exact permit, the wrong
Type ID, an absent permit, a different destination Position and a
different genesis. It also exercises the immutable permit Lock.
Developer and Architect produce identical ELF and candidate bytes and
agree on validation outcomes and successful cycle counts.

## Atomic withdrawal and redeposit

Opted-in deployments compile the dedicated export and import Position
entries. Each entry uses its regular lifecycle path in mode 0. Mode 1
consumes two exact pool predecessors with their reserves, the two
current Positions, and one untyped owner funding Cell.

| Coordinates | Inputs | Outputs |
| --- | --- | --- |
| 0–3 | Source pool, reserves A/B, Position | Their exact successors |
| 4–7 | Destination pool, reserves A/B, Position | Their exact successors |
| 8 | Owner-funded CKB Cell | Refund A |
| 9 | | Refund B |
| 10 | | Owner change containing the 32-byte command hash |

The same typed command appears in both generated Position entry
witnesses. Both verify its hash against the owner-signed raw
transaction and require the immutable permit. Each pool Type
authenticates its own continuing custody, tick root and funding proof.
Each Position Type verifies its accrued fee balance and its own
liquidity delta. The exact owner refunds, network fee and capacity
debit are checked over the whole transaction. A zero asset refund
has the occupied capacity of an empty untyped Cell.

The signed CKB-VM fixture initializes real pools and Positions under
distinct executable hashes, issues their actual test assets and
publishes the policy Cell under its native Type ID. It verifies shared
Developer and Architect artifact and ABI bytes through the executed
migration. The fixture exercises partial and full source withdrawal,
an unchanged command after a competing target update, and fee claims
that remain on the exhausted source Position. The layout above covers
the explicit skip branch.

The pinned-node lane runs the same skip branch through the standard
wallet SDK. It reconstructs both confirmed tick trees, admits both
deployments, and verifies that the node rejects the signed original
after its destination predecessor is spent. Its replacement retains
the original command and carries a fresh holder signature. The
Developer default uses frozen-source admission. The Architect run
adds independent verification of each authored group.
[Pinned-node reproduction](../../ckb-sdk-builder/README.md#atomic-concentrated-position-migration)

```sh
cargo test --locked -p cellscript --test finance_concentrated_position_migration
cargo test --locked -p cellscript --test finance_concentrated_pool signed_concentrated_migration_settles_two_deployed_position_policies
```

## Selected destination swap

The nine inputs stay in the same order. Outputs 0–7 carry the pool,
reserve and Position successors. Output 8 carries the swap receipt.
The split deployment also carries a funding receipt at output 9. The
last three outputs carry the two asset refunds and the owner change
with the signed command hash.

The Position Types bind the selected direction, amount mode, limit,
price limit, step limit and deposit to the command. The receipt
validates the source withdrawal proceeds, crosses authenticated
destination ticks as needed, and verifies the destination deposit
and Position fee accounting against the post-swap state. Both receipt
architectures enforce the same signed terms. The single-receipt entry
checks both proofs in one Type group. The split entry binds the exact
funding Type to the swap receipt and the destination deployment.

```sh
cargo test --locked -p cellscript --test finance_concentrated_pool signed_migration_rebalances_with_both_range_receipt_architectures
```

[CellScript command and permit](src/lib.cell) · [SDK quote](../../finance_client/concentrated_position_migration.rs)
