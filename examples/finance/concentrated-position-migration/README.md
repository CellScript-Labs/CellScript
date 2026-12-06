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

The quote and permit are the inputs for a future atomic node lane. The
two pool Types and two Position Types still need to enforce the command's
value movement, owner signature and capacity constraints in the same
live transaction. The current CKB-VM evidence covers command and permit
admission.

```sh
cargo test --locked -p cellscript --test finance_concentrated_position_migration
```

[CellScript command and permit](src/lib.cell) · [SDK quote](../../finance_client/concentrated_position_migration.rs)
