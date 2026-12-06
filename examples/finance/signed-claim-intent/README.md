# Scoped signed claim redemption

A holder can move a backed typed-asset or native CKB claim into custody
under the corresponding Lock entry.
The holder creates a Type ID Cell that stores the immutable authorization
scope and the current nonce. The vault, any separate reserve and the claim continue to use
their deployed Types and Locks. During redemption the claim Type still
verifies one-to-one backing and the exact reduction of claim supply.

The scope encodes the owner Lock, owner BIP340 key, delegate Lock, recipient
Lock, vault Type, vault controller Lock, underlying asset Type and claim Type,
in that order. It then encodes maximum burn and minimum payment as little-endian
`u128` values, and maximum fee and maximum payment Cell capacity as
little-endian `u64` values. The immutable scope is 304 bytes. A nonce and a
32-byte registration commitment follow it.

The 152-byte signing preimage concatenates the authorization tag, the network
domain, genesis hash, full mandate Type ID Script hash, CKB BLAKE2b-256 of
the scope, and little-endian nonce. The owner signs the CKB BLAKE2b-256
digest of those bytes. This domain separates a claim redemption from a
swap intent. Both routes use the same scope. Registration and execution
compare the first HeaderDep's packed-header hash with the pinned genesis.
The typed entry uses `CSFIN-CLAIM-V1!!`. The native entry uses
`CSFIN-CKBCLM-V1!` with an all-zero asset field in the scope.

## Typed-asset transaction layout

Select the `verify` Lock entry.

| Absolute index | Input | Output |
| --- | --- | --- |
| 0 | Mandate state | Continuing vault |
| 1 | Vault | Continuing reserve |
| 2 | Reserve | Exact typed payment under the recipient Lock |
| 3 | Claim in custody | Residual claim or untyped capacity rebate under the mandate Lock |
| 4 | Delegate fee input | Continuing mandate state |
| 5 | | Delegate change |

Use vault coordinates `(1, 0)` in the existing claim Type witnesses for the
vault and the claim. The mandate state occupies the first input in its Lock
group. Its Lock witness and the claim Type's witness then occupy distinct
`WitnessArgs.input_type` slots. Ordinary vault admission preserves the
vault, reserve and claim storage capacities. The mandate preserves its
own state capacity and binds the exact payment, recipient, delegate and
fee. The delegate's native signature authorizes the final transaction.

## Native CKB transaction layout

Select the `verify_native` Lock entry. Native backing is the vault Cell's
capacity above occupied capacity.

| Absolute index | Input | Output |
| --- | --- | --- |
| 0 | Mandate state | Continuing native vault |
| 1 | Native vault | Untyped CKB payment under the recipient Lock |
| 2 | Claim in custody | Residual claim or untyped capacity rebate under the mandate Lock |
| 3 | Delegate payment storage input | Continuing mandate state |
| 4 | Delegate fee input | Delegate change |

Use the same vault coordinates `(1, 0)` in the Claim Type witnesses at
inputs 1 and 2. The payment and payment storage Cells have empty data.
The delegate's native Lock signs both funding inputs. The payment storage
input covers exactly the occupied capacity of the recipient Cell, whose
remaining capacity equals the burned Claim amount in shannons. The
mandate caps the total payment Cell capacity and the transaction fee.
The same Claim Type preserves backing and the exact custody capacity.

## Mandate operations

| Operation | Witness tag | Effect |
| --- | ---: | --- |
| Execute registered | 0 | Redeem with the current on-chain commitment |
| Execute detached | 1 | Redeem with the owner's BIP340 signature |
| Register | 2 | Record the authorization at the current nonce |
| Revoke | 3 | Advance the nonce and clear the registration |
| Refund | 4 | Return the remaining ticket or the full-burn rebate to the owner |

Each execution advances the nonce and clears the commitment. Registration
and revocation consume only the mandate state and an owner-signed funding
input. Refund requires the state, custody Cell and owner-signed funding
input, then pays the exact ticket or rebate to the owner. The owner may
recover a partial ticket or the capacity remaining after a full redemption.

## Reproduction

Freeze the actual chain genesis, native signer code, claim Type code and
separately built NovaSeal verifier code into the package snapshot. The
[client](../../finance_client/signed_claim_intent.rs) encodes the scope and
the canonical digest. Use the same pinned
[BIP340 build](../signed-intent/README.md#executable-evidence) at direct
CellDep index 7.

```bash
CELLSCRIPT_FINANCE_BIP340_ELF=/absolute/path/to/novaseal_btc_verifier_riscv \
  cargo test --locked -p cellscript --test finance_protocol \
  delegated_claim_redemption_matches_authorization_and_retains_vault_conservation \
  -- --ignored --nocapture
```

The fixture compares signed registered and detached candidates against the
same vault and nonce, then rebuilds after an independent redemption spends
the vault predecessor. It checks partial redemption, nonce reuse, revocation,
full redemption and owner recovery of the exact claim Cell capacity.
The archived cases are written to
`target/finance-protocol-evidence/signed-claim`.

The [pinned private-node fixtures](../../ckb-sdk-builder/README.md#delegated-typed-asset-claim-redemption)
uses the same BIP340 executable and runs both SDK-signed candidates through
`dry_run_transaction` and `test_tx_pool_accept`. The matched candidates differ
only at the mandate witness. Separate transactions commit each authorization
mode, check stale vault inputs and revoke a live detached signature. After the
final redemption, it confirms the owner's capacity refund and reconciles the
live backing with the independent holder's Claim balance. The native
fixture also redeems that balance and confirms empty live backing.
