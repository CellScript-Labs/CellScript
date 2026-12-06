# Scoped signed swap intents

A CKB Type ID identifies the mandate's live state. Its companion asset Cell
has the same Lock, whose argument names that exact Type ID Script hash.
The owner funds both Cells with a native CKB signature. The state fixes the
owner's complete Lock and x-only BIP340 key, delegate, recipient, exact pool
Type and controller Lock, both exact asset Types, maximum A debit, minimum B
receipt, and fee and custody-capacity ceilings. The compiler's ordinary
fixed Cell encoder produces the packed state.

## Authorization and revocation

The registered path consumes an owner-signed registration of the current
scope and nonce. The detached path verifies a BIP340 signature over the same
scope and nonce at execution. Both require the exact delegate's native
signature over the final CKB transaction. The pool runs the ordinary
composed A-for-B swap verifier. The mandate Lock independently checks the
actual pool debits and credits and the final recipient. Successful
execution advances the nonce and clears the registered commitment.

An intervening swap may replace the pool predecessor while leaving the
mandate live. The delegate can re-quote and sign the new CKB transaction
within the same owner's limits. The owner can advance the nonce without
trading. Revocation spends the same state Cell execution requires, so the
two transitions compete for one predecessor. The owner can also close the
mandate and recover its remaining A and capacity, less the actual bounded
transaction fee.

| Operation | Witness tag | State transition |
| --- | ---: | --- |
| Execute registered | 0 | Consume the registered commitment and advance the nonce |
| Execute detached | 1 | Verify the owner signature and advance the nonce |
| Register | 2 | Write the authorization hash at the current nonce |
| Revoke | 3 | Advance the nonce and clear the registration |
| Refund | 4 | Close the Type ID and return all assets and capacity to the native owner |
| Execute registered in a batch | 5 | Consume this mandate's registered batch commitment and advance its nonce |
| Execute detached in a batch | 6 | Verify this mandate's batch signature and advance its nonce |
| Register a batch permit | 7 | Write the batch authorization hash at the current nonce |

Every entry has a `u64` operation tag and a 64-byte signature field.
The fixture passes zeros to the generated witness encoder for operations
that use native signing or a prior registration.

## Two-mandate batch

Two independently funded mandates can execute A-for-B swaps against distinct
pool Type IDs in one CKB transaction. Each owner authorizes their own
mandate and can pair it with another valid mandate under the same delegate.
The asset Types can be shared across both pools. Both mandate Locks run
and check their own pool, assets, debit, credit, recipient, custody capacity
and nonce. Each enforces its fee ceiling against the entire transaction fee.
The delegate signs one funding input and receives the single native change
Cell.

| Role | First input | Second input | First output | Second output |
| --- | ---: | ---: | ---: | ---: |
| Pool state | 0 | 5 | 0 | 6 |
| Reserves A and B | 1, 2 | 6, 7 | 1, 2 | 7, 8 |
| Mandate state | 3 | 8 | 3 | 9 |
| Asset A in custody | 4 | 9 | 4 | 10 |
| Recipient receives B | | | 5 | 11 |
| Delegate fee and change | 10 | | 12 | |

The pool witnesses use input/output base coordinates `(0, 0)` and
`(5, 6)`. The owner authorization witnesses occupy indices 3 and 8.
The registered and detached modes can be mixed. Both mandate executions
must pass and both nonces advance atomically. Revoking one mandate spends
its state independently. A rebuilt batch may keep the other mandate's
permit and must obtain a fresh authorization for the revoked participant.

Batch permits use the `CSFIN-BATCH-V1!!` signing tag and the same packed
message fields below. Each permit scopes the signer's own leg and allows
its delegate to select the other authorized leg. The replay window is one
consumption of the live mandate nonce.
[Private-node batch fixture](../../ckb-sdk-builder/README.md#two-mandate-swap-batches)

## Exact authorization bytes

The mandate data consists of a 304-byte immutable scope, a little-endian
`u64` nonce and a 32-byte registered commitment. An all-zero registration
field signifies the absence of registration. The scope packs eight
32-byte hashes in declaration order, two little-endian `u128` amounts
and two little-endian `u64` capacity limits.

The 152-byte authorization message concatenates the 16 ASCII bytes
`CSFIN-A-TO-B-V1!`, the deployment's 32-byte network label, its 32-byte
genesis binding, the 32-byte mandate Type ID Script hash, the 32-byte CKB
BLAKE2b hash of the scope, and the little-endian nonce. BIP340 signs the
CKB BLAKE2b-256 digest of that message. The network label also matches the
authenticated pool data. Each execution and registration requires the
deployment genesis as the first transaction HeaderDep. The Lock hashes the
complete packed header through `HeaderDepView.hash` and compares all 32 bytes
to the frozen genesis. CKB nodes check HeaderDep membership in their canonical
chain. The owner uses the ordinary native Lock path for revocation and refund.
The current profile uses nonce revocation and has no clock field.

The detached verifier is the exact `cellscript-btc-bip340-ipc-v0` build
from NovaSeal revision `611b104f3b9a5749e6247c6c6cd2f79ecb265a4c`.
Its CKB data hash is
`988bab12eab02ebfccc2d2a84da46f4119c5343797ada24104683e61cd07d26e`.
The controller checks that hash on the same resolved CellDep it spawns.
The Rust deployment helper materializes the genesis and code pins in a
fresh package snapshot.
[Signature verifier ABI](../../../docs/CELLSCRIPT_SIGNATURE_VERIFIER_ABI.md)
[Deployment and message builder](../../finance_client/signed_intent.rs)

## Executable evidence

Build the verifier with the pinned Rust toolchain and the
`build_reproducible_release.sh` in the NovaSeal verifier crate. Then run:

```sh
CELLSCRIPT_FINANCE_BIP340_ELF=/absolute/path/to/novaseal_btc_verifier_riscv \
  cargo test --locked -p cellscript --test finance_protocol \
  delegated_intent_nonce_requote_and_revocation_execute_with_real_signatures -- --ignored --nocapture
```

The VM fixture runs both authorizations against the same raw transaction,
then signs a rebuilt transaction after an independent market swap. It
consumes the nonce, exercises the revoked world state, and reconciles the
owner refund. Both modes reject a missing header and a different resolved
header. The archive stores the original transactions, packed headers, resolved
inputs and verifier dependency in `target/finance-protocol-evidence/signed-intent`.
The VM uses locally resolved headers.
[VM fixture](../../../tests/support/finance_signed_intent.rs)


The [pinned private-node lane](../../ckb-sdk-builder/README.md#signed-swap-intents)
repeats registration, both swap modes, late rebuilding, nonce rejection,
revocation and refund through the public CKB SDK. The node compares two
witnesses on the same raw transaction before any spend and rejects a
different canonical HeaderDep at the mandate Lock.
