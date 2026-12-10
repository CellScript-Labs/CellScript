# Independent concentrated protocol fee custody

The vault holds the protocol share of swaps in two dedicated reserve Cells.
It uses the same fee policy, rate ceiling, per-step rounding and beneficiary
as [in-pool custody](../concentrated-pool/README.md#protocol-treasury-profile).
The Pool Type permanently selects the custody mode at genesis.

The vault's 32-byte Type argument is the exact Pool Type hash. The vault
opens with zero balances in the same transaction as the pool. It authenticates
the origin, fee policy, beneficiary and settlement deployment. Its State Lock
commits the Vault Type hash. The existing Reserve Locks commit the vault,
its State Lock and each asset. The vault authenticates both reserve siblings
by outpoint and preserves their capacities.

On a trade, the Pool and Swap Receipt Types verify the pool-side balances
and signed wallet order. The receipt computes the protocol share from the
authenticated fee tape and checks the exact delta in the sold asset's vault.
The vault verifies the matching pool transition and exact receipt. Its two
reserve siblings settle the actual asset transfer. A zero protocol share
allows the trade to leave the vault unspent.

The beneficiary collects by spending the vault and its two reserves alongside
a standard signing input. The same live fee policy authenticates the
beneficiary. The six witness words select the vault and pool coordinates
and the exact collection amounts. A collection uses zero coordinates and
pays both amounts directly from vault reserves. The pool and its positions
remain live. The governor has authority over rate updates.

The [SDK example](../../ckb-sdk-builder/README.md#concentrated-protocol-treasury)
runs this package alongside in-pool custody on a pinned CKB node. It exercises
standard CKB capacity funding and two Type-backed reserve assets.

Generate the SDK from the frozen vault package with
`cellc gen-builder --frozen --entry-action verify --target typescript`.
It selects the same executable as `cellc build --frozen --entry-action verify`.
Select `--artifact-assurance independent` for Architect evidence.

## Collect into backed Claims

Deploy `ProtocolVault.verify_with_claims` with the exact
`Claim.verify_reserve_deposit` ELF hash in the fee-deployment package.
Trade accrual and the six witness words stay the same. A Claim withdrawal
uses zero coordinates and follows the [reserve deposit layout](../claims/README.md#protocol-fee-reserve-deposits).
It spends the same protocol vault, reserve siblings and signed beneficiary
funding as a wallet withdrawal. It may deposit each nonzero amount into
a separate vault for that asset and mint the corresponding Claim to the
beneficiary. The pool remains live throughout collection and redemption.
The same `verify_with_claims` deployment also accepts the existing
six-output wallet collection.
