# Scoped delegated Position fee collection

A holder grants fee-collection authority by transferring one existing
concentrated Position into custody and creating a mandate Type ID Cell in the
same owner-signed transaction. The existing Position Type checks that transfer,
the fee accounting, and the eventual return to the owner. The existing pool
and reserve Scripts authenticate the continuing balances and both tick
openings. The mandate adds the authority to execute one bounded fee collection
at the current nonce.

The immutable 384-byte scope stores nine full hashes in order. These identify
the owner Lock, owner BIP340 key, delegate Lock, beneficiary Lock, pool Type,
pool controller Lock, both asset Types, and the Position Type. Five
little-endian `u128` fields bind the Position liquidity and the minimum and
maximum amounts for both assets. Two little-endian `u64` fields cap the fee
and the combined capacity of the payout Cells. The state also stores an
eight-byte nonce, a 32-byte registration commitment, and an eight-byte
pending-payment flag.

The owner authorizes the CKB BLAKE2b-256 digest of a 152-byte preimage.
It contains `CSFIN-POSFEE-V1!`, the network domain, the genesis header hash,
the full mandate Type ID Script hash, the CKB BLAKE2b-256 scope hash, and the
little-endian nonce. Registration and execution compare the actual first
HeaderDep with the pinned genesis. The old and new Position must retain the
same liquidity. The retained Position capacity, the fee, and both payment
amounts and asset identities are checked before authorizing collection.

| Absolute index | Collect input | Collect output |
| --- | --- | --- |
| 0 | Mandate state | Continuing pool |
| 1 | Pool | Continuing reserve A |
| 2 | Reserve A | Continuing reserve B |
| 3 | Reserve B | Continuing Position |
| 4 | Custodied Position | Fee custody A |
| 5 | Delegate fee funding | Fee custody B |
| 6 | | Continuing mandate |
| 7 | | Delegate change |

The mandate reads its entry witness at index 0. The pool and Position read
coordinates `(1, 0)` in their own witness slots at indices 1 and 4. The
pool witness also carries the authenticated tick openings. Both fee Cells
use the mandate Lock, as required by the Position Type's owner-payout rule.
A zero amount uses an empty, untyped Cell at the corresponding coordinate.
The delegate pays for the new fee Cells and signs the final CKB transaction.

| Operation | Mode | Authority and result |
| --- | ---: | --- |
| Collect registered | 0 | Delegate signs the transaction and presents the registered commitment |
| Collect detached | 1 | Delegate signs the transaction and presents the owner's scoped BIP340 signature |
| Register | 2 | Owner records the digest at the current nonce |
| Revoke | 3 | Owner advances the nonce and clears the registration |
| Release | 4 | Owner releases the exact two sibling fee Cells to the scoped beneficiary |
| Exit | 5 | Owner recovers the Position and the full mandate Cell capacity |

Both collection routes advance the nonce, clear the registration and create
one outstanding payment pair. Release takes the exact sibling out points
from that collection transaction. It preserves each Cell's capacity, Type
and data while replacing its Lock with the authorized beneficiary Lock.
Release clears the pending flag so the mandate can collect again. Exit
requires the pending flag to be clear and uses the Position Type's ordinary
owner transfer rules.

The payout requires a separate release transaction because the deployed
Position Type pays the current owner Lock. Custody allows the package to
reuse this existing authority boundary. The mandate pins the same BIP340
verifier used by the [signed swap](../signed-intent/README.md) at resolved
CellDep index 8. The [SDK fixture](../../ckb-sdk-builder/README.md#delegated-concentrated-position-fees)
uses the registered and detached forms with identical signed transaction
requirements on the pinned private node.
