# Concentrated pool fee policy

A fee policy Cell stores its network domain, revision and two unsigned
basis-point rates. Its owner controls the Cell with the standard CKB
SighashAll Lock. The Type derives the policy identity from its creation
input and output position. Every update keeps the same Type, Lock,
capacity and network and advances the revision by one. Each configured
rate is at most 1,000 basis points.

A [governed pool](../concentrated-pool/README.md#governed-fee-profile)
commits the policy Type hash and an immutable fee ceiling. The pool
and [governed swap receipt](../concentrated-swap/README.md#governed-lp-swap-fees)
pin this policy verifier's code hash. A signed trade includes the live
policy as a CellDep, with both configured rates within the pool ceiling.
Exact-input orders use the base rate. Exact-output orders use the rate
selected by the pool's operation permission. A swap receipt carries
the version and effective fee checked against that specific live policy.

Governance updates replace the policy Cell under its signing Lock.
Swaps can share the same policy CellDep without consuming it. State
rules and capacity preservation are enforced by the policy Type during
creation and update. The swap reads that authenticated state and
deterministically evaluates its fee selection.

All accrued trade fees belong to active LP positions in this profile.
Protocol beneficiaries and extension obligations have their own
packages and authority rules. See the [paired node fixture](../../ckb-sdk-builder/README.md#governed-concentrated-fees).

## Protocol share and beneficiary

The `verify_treasury` deployment uses a 96-byte `TreasuryPolicy`.
The original schedule fields are followed by a `u64` protocol share
in basis points and the full beneficiary Lock hash. The share is in
`1..=10000`. Both values are fixed when the policy is created and
preserved by each signed rate update. The fee governor controls the
schedule. The beneficiary signs every withdrawal of accrued protocol
assets with the standard CKB signing Lock.

The corresponding pool admits the exact treasury policy and receipt.
The fee share is rounded down for each executed tick step before
updating LP growth. Principal and the other fee and Claim balances
follow their existing rules. See the [treasury node fixture](../../ckb-sdk-builder/README.md#concentrated-protocol-treasury).
