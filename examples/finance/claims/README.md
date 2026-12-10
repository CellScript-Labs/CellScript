# Fully backed custody claims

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

### Delegated typed-asset redemption

The [signed claim mandate](../signed-claim-intent/README.md) uses these same
vault and claim Types. Its separate custody Lock allows a named delegate to
redeem a bounded amount to the holder's chosen recipient under a registered
commitment or a detached signature. The ordinary claim Type still accounts
for the exact payment, reserve and residual ticket.

### Constant-product swap

Set `swap_pool_code_hash` to the exact deployed finance pool Lock binary's
CKB data hash. The pool and the vault use the same network domain. A zero
binding disables swap payments. The ordinary redemption path remains
available in either deployment.

The signed claim input funds an existing composed pool-swap mode. The
transaction transfers backing directly from the vault reserve into the
sold-side pool reserve. The bought-side pool reserve pays the claim holder.

| Vault-relative offset | Inputs | Outputs |
| --- | --- | --- |
| 0 | Vault | Continuing vault |
| 1 | Vault reserve | Continuing vault reserve |
| 2 | Holder's claim | Bought asset under the holder's input Lock |
| 3 | Pool state | Residual claim or empty capacity refund |
| 4 | Pool reserve A | Continuing pool state |
| 5 | Pool reserve B | Continuing pool reserve A |
| 6 | Optional fee funding | Continuing pool reserve B |

Give the pool witness the absolute bases of its input and output state.
Use its composed swap mode with the signed trade direction, amount and
slippage bound. The claim verifier checks the exact pool identity across the
transition, the actual reserve deltas, the holder's payment and unchanged LP
supply. The pool verifier checks its own quote and continuing reserve Cells.
The holder signs the transaction containing those outputs.

### Constant-product liquidity deposit

Two claim Cells under the same holder Lock can fund both sides of a deposit.
Use the same exact pool deployment binding as for swaps. The pool's mode 9
uses the ordinary deposit quote and accepts the proposed maximum amounts
and minimum LP shares. The signed transaction moves both assets directly
from their respective vault reserves into the pool's existing reserves.
The received LP Cell is separate from the remaining claim Cells.

| Absolute index | Inputs | Outputs |
| --- | --- | --- |
| 0 | Pool state | Continuing pool state |
| 1 | Pool reserve A | Continuing pool reserve A |
| 2 | Pool reserve B | Continuing pool reserve B |
| 3 | A vault | New LP shares under the holder Lock |
| 4 | A vault reserve | Continuing A vault |
| 5 | A claim | Continuing A vault reserve |
| 6 | B vault | A claim change or empty capacity refund |
| 7 | B vault reserve | Continuing B vault |
| 8 | B claim | Continuing B vault reserve |
| 9 | Optional fee funding | B claim change or empty capacity refund |

Use pool bases `(0, 0)`, A vault bases `(3, 4)` and B vault bases
`(6, 7)`. Each vault uses its own coordinates in the vault and claim
group witnesses. Each claim debit must equal the increase of its pool
reserve. The corresponding vault supply decreases by that debit. Both
claim checks independently bind the same LP Cell to their holder Locks.
Unspent claim units stay in the original claim class. A fully consumed
claim returns its capacity to the holder.

### Native CKB vault

The all-zero asset field identifies native CKB on the vault's bound
network. Its state Cell holds the backing directly. The actual capacity
above the state Cell's measured occupied capacity equals the outstanding
claim supply in shannons. The state retains its occupied capacity when
all claims are redeemed. Use `ClaimDeployment::open_native` to derive
the vault and claim Scripts and construct the state output.

| Offset | Deposit inputs | Deposit outputs | Redemption inputs | Redemption outputs |
| --- | --- | --- | --- | --- |
| 0 | Native vault | Continuing vault | Native vault | Continuing vault |
| 1 | Empty untyped wallet funding | Issued native claim | Holder's native claim | Empty untyped payout |
| 2 | Additional transaction funding, as needed | Empty untyped wallet change | Empty untyped payout storage input | Residual claim or empty capacity refund |

The deposit moves the exact issued shannons from the wallet into vault
principal. The funding Cell also covers the new claim Cell's measured
storage and returns the remaining capacity to its own Lock. The claim Cell
and vault keep their separate storage. The redemption payout contains
exactly the redeemed principal plus its measured occupied capacity.
The separately authorized storage input supplies that payout occupancy.
The input claim Lock authorizes the destination and receives the residual
claim or empty refund with its original capacity. Transaction fees use
additional transaction capacity outside these matched flows.

The [capacity SDK](../../finance_client/native_capacity.rs) measures
both occupied and available balances from actual CellOutput shapes. The
vault, claim, payout and refund continue to use their ordinary respective
CKB Lock and Type groups.

### Claim-funded native CKB swaps

The claim deployment binds the exact native pool Lock code. A native
claim can fund a token purchase, and a token claim can fund a CKB
purchase. Both directions admit exact input and exact output through
pool modes 5 through 8. The vault and pool read the same actual
transition. The sold reserve increase equals the claim and backing
debit. The remaining claim or empty capacity refund keeps the actual
input claim Lock and capacity.

| Role | Sell native claim | Sell token claim |
| --- | --- | --- |
| Vault input and output | 0 and 0 | 0 and 0 |
| Claim input | 1 | 2 |
| Payment output | 1, token | 2, native |
| Claim change or capacity refund output | 2 | 3 |
| Pool input and output state | 2 and 3 | 3 and 4 |
| Payout storage input | Included in holder funding | 6 |
| Holder funding input | 5 | 7 |
| Holder capacity change output | 6 | 7 |

The pool and the vault continue their corresponding reserves at their
ordinary adjacent coordinates. The token-funded CKB purchase spends a
separate signed input with exactly the payout Cell's occupied capacity.
The bought CKB is the capacity above that floor. The pool requires the
same holder Lock on the storage input, fee funding and payment.

The verifier admits at most 32 inputs and 32 outputs, with a maximum amount of
`1,000,000,000,000` base units per Cell or vault. The SDK exposes typed vault,
reserve and claim identities and field encodings. The accounting model matches
observed custody, outstanding claims and wallet amounts.

[Cell builder](../../finance_client/claim_cells.rs) · [Accounting model](../../finance_client/claim_accounting.rs)

### Claim-funded concentrated swaps

A concentrated deployment selects the separate `verify_range` Claim Type
entry. It checks the standard CKB signing Lock on the spent Claim, the
actual payout to that holder, and the matching sold and bought reserve
deltas. Both reserves must belong to the same live pool Type and its
state controller. The Claim and its vault backing decrease by the same
realised amount. A partial redemption preserves the Claim Type, holder
Lock and capacity. A full redemption returns the Claim Cell's capacity
to the holder.

Each leg places the vault, vault reserve and Claim immediately before the
pool state and its two reserves in the inputs. The outputs place the vault,
backing, payout and residual Claim or capacity refund before the successor
pool state, reserves and receipt. The [concentrated swap receipt](../concentrated-swap/README.md#fund-a-swap-with-a-backed-claim)
binds the exact Claim artifact, checks the realised debit and payout, and
replays the pool's authenticated swap. The original `verify` deployment
continues to handle the constant-product and native pool paths.

### Claim redemption in a concentrated batch

The `verify_range_batch` deployment also releases typed backing into
the ordered ledger shared by several concentrated pools. A signed
redemption credits the actual ticket holder at the point where the
row occurs. Every debit uses the balance at that point in the tape.
The vault independently checks that its supply and backing fall by
the sum of its redemption rows. A partial release preserves the
ticket's Type, Lock and capacity. A full release returns its capacity
under the same Lock.

The Claim verifier follows the exact reserve siblings of each pool
and reconciles the signed reserve deltas, every wallet opening and
closing amount, and each vault's own input and output coordinates.
The receipt verifies curve fills and pins the exact Claim code.

[Shared settlement layout](../concentrated-swap/README.md#claim-redemption-in-the-multi-pool-ledger)

### Protocol fee reserve deposits

Use the `verify_reserve_deposit` Claim artifact to collect concentrated
protocol fees directly into typed-asset Claim vaults. Its entry witness
is `vault_input`, `vault_output`, and `from_reserve`, all `u64`.
`from_reserve = 0` covers vault opening, wallet deposits, transfers and
ordinary redemptions. `from_reserve = 1` selects the reserve deposit.

A fee collection begins with the source state and its two actual reserve
siblings as inputs 0 through 2, followed by the beneficiary's signed
funding input. Each nonzero fee amount adds one ClaimVault and reserve
input pair in asset order. The transaction preserves the source state and
reserve identities at outputs 0 through 2. In-pool custody also creates
its signed beneficiary receipt at output 3. After that prefix, all
continuing ClaimVault and reserve pairs precede all newly minted tickets.
The last output returns funding change. The vault and ticket groups
reference the same vault input and output coordinates.

Each receiving vault checks the corresponding source reserve's exact
decrease, including the reserve Lock, asset and sibling outpoint. Its
previous and next supplies equal their respective physical reserve amounts.
The collector authenticates the live fee policy and pins the exact Claim
Type code. It jointly checks the receiving vault's asset, supply increase
and ticket amount, and binds the ticket to the beneficiary's signing Lock.
The ordinary redemption path pays the holder in the same asset and
preserves the residual ticket's capacity or returns it as plain CKB.

[Matched node fixture](../../ckb-sdk-builder/README.md#concentrated-protocol-fee-claims)

## Verification

```sh
cargo test --locked -p cellscript --test finance_backed_claims --test finance_claim_accounting -- --nocapture
cargo test --locked -p cellscript --test finance_protocol backed_claims_pay_both_directions -- --nocapture
cargo test --locked -p cellscript --test finance_protocol backed_claims_fund_an_atomic_pool_deposit -- --nocapture
cargo test --locked -p cellscript --test finance_protocol claims_fund_both_directions_and_amount_modes -- --nocapture
```

The [roadmap report](../../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md)
records signed transaction evidence and the remaining DeFi integrations.


## Claim-funded concentrated extension fees

`verify_range_extension` authorizes an adjustment against an exact
concentrated extension vault. The Claim and backing fall by the signed
upfront debit. The continuing pool receives the curve gross, and a prefunded
rebate returns a real asset Cell to the signing Claim holder. A full
redemption returns the Claim ticket's full capacity.
[Signed layout and execution routes](../concentrated-extension/README.md#claim-funded-swaps)
