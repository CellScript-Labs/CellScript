# Fully backed typed-asset claims

A vault holds a single exact finance asset Type. Its outstanding claim supply
matches the amount in its continuing reserve Cell. The same deployed Data2 Type
code validates the vault and the transferable claims. The controller and
reserve use the existing concentrated state Lock and finance reserve Lock.
The tracked deployment package accepts a build-specific network domain and
code hashes for the asset, reserve and controller. Populate those bindings
before locking and building the package.

## Identities and data

| Cell | Data fields in order | Type args |
| --- | --- | --- |
| Vault | Network hash, full underlying Type hash, `u128` supply, `u64` revision | Hash of `u64(1)`, network, asset Type hash, origin OutPoint and `u64` output index |
| Reserve | `u128` amount, vault Type hash, controller Lock hash, underlying Type hash | Underlying asset's original args |
| Claim | Positive little-endian `u128` amount | Full vault Type hash |

Use CKB BLAKE2b-256 on the packed little-endian origin fields. A vault starts
at revision zero with a zero balance. Multiple origins for the same asset
produce separate classes of claim. Its state Lock args bind its full Type
hash. The reserve Lock args bind the 96-byte tail of its data. Every successor
uses the exact state Type and Lock and preserves both custody Cells' capacities.
The consumed reserve must be the next output of the transaction that created
the consumed vault. The state and reserve remain live at zero supply.

## Transaction coordinates

Pass the absolute vault input and output indices to `verify`. Use them in the
witness for the vault group and in every claim group that changes supply.
Genesis uses the input index of its origin. Transfers with equal claim totals
need a valid entry witness and can pass zero for both indices.

| Offset | Deposit inputs | Deposit outputs | Release inputs | Release outputs |
| --- | --- | --- | --- | --- |
| 0 | Vault | Vault | Vault | Vault |
| 1 | Reserve | Reserve | Reserve | Reserve |
| 2 | Underlying asset | New claim | Claim | Underlying payment |
| 3 | Optional funding | Underlying change if due | Optional funding | Residual claim or empty capacity refund |

A deposit binds the new claim and any underlying change to the funding Lock.
An exact deposit carries the funding Cell capacity into the claim. With
underlying change, its Cell keeps that capacity and the new claim has its own
funding. Owner-authorized transfers can split and merge claim Cells of the same
full Type under the normal group signature and amount checks.

A release burns the exact paid amount. The claim holder's input Lock authorizes
the asset output, which can pay the holder or a specified recipient. A partial
release returns the residual claim and its capacity to the same holder. A full
release returns that capacity in an empty untyped Cell under the holder's Lock.
The signed transaction accounts separately for payment Cell funding and fees.

The verifier admits at most 32 inputs and 32 outputs, with a maximum amount of
`1,000,000,000,000` base units per Cell or vault. The SDK exposes typed vault,
reserve and claim identities and field encodings. The accounting model matches
observed custody, outstanding claims and wallet amounts.

[Cell builder](../../finance_client/claim_cells.rs) · [Accounting model](../../finance_client/claim_accounting.rs)

## Verification

```sh
cargo test --locked -p cellscript --test finance_backed_claims --test finance_claim_accounting -- --nocapture
```

The [roadmap report](../../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md)
records signed transaction evidence and the remaining DeFi integrations.
