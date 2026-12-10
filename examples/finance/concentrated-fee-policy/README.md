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
