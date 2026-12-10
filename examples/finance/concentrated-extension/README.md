# Independently backed concentrated extension fees

The opt-in concentrated treasury pool opens one extension vault in the same
transaction as the pool. The vault Type arguments bind the exact Pool Type
hash. The vault also verifies the pool's origin, both assets, chain scope,
receipt deployment and live treasury policy. Its standard CKB signing Lock
belongs to an authority distinct from the rate governor and protocol beneficiary.

The state stores the extension's fixed charge and rebate caps, revision and
two balances. Both reserve Locks commit the exact Vault Type, its authority
Lock and the corresponding asset. The vault checks reserve sibling OutPoints,
identities, amounts and capacities on every continuation. The two Asset Types
enforce full transaction conservation.

## Signed adjustment

The trader and extension authority both sign a swap and its trailing proof.
The curve, tick openings, rate and protocol allocation use the concentrated
treasury rules. An adjustment applies to the asset sold. For a base gross
input G, charge C and rebate R, the trader must fund G + C before R is credited.
The signed aggregate debit cap applies to G + C. The vault adds C or subtracts R
from the sold-asset reserve and preserves the other reserve. It demands
prefunding for R and checks each amount against its own configured cap. A zero
adjustment uses kind 0 and amount 0.

| Slot | Input | Output |
| --- | --- | --- |
| 0 through 2 | Pool and two live reserves | Continuing pool and reserves |
| 3 | Sold asset under the trader's Lock | Swap Receipt Type |
| 4 | Trader capacity funding | Bought asset under the trader's Lock |
| 5 | Extension vault under its authority Lock | Sold asset refund to the trader |
| 6 and 7 | Extension reserve A and B | Continuing extension vault and reserve A |
| 8 | | Continuing extension reserve B |
| 9 | | Trader capacity change |

### Claim-funded swaps

The Claim deployment can also fund the full upfront debit from an existing
reserve-backed ticket. Its reserve falls by G + C, the traded reserve
receives G, and the extension reserve receives C or pays R. The signing
holder gets the bought asset and receives any rebate as a separate Cell of
the sold asset. The remaining Claim represents the unused backing. A full
redemption returns the exact ticket capacity in a plain Cell.

| Slots | Inputs | Outputs |
| --- | --- | --- |
| 0 and 1 | Claim vault and sold-asset backing | Continuing Claim vault and backing |
| 2 | Holder's Claim ticket | Bought asset under the holder's Lock |
| 3 | Pool | Remaining Claim or returned ticket capacity |
| 4 and 5 | Pool reserves A and B | Continuing pool and reserve A |
| 6 | Extension vault under its authority Lock | Continuing pool reserve B |
| 7 | Extension reserve A | Swap Receipt Type |
| 8 | Extension reserve B | Sold-asset rebate or a plain Cell for zero |
| 9 | Holder capacity funding | Continuing extension vault |
| 10 and 11 | | Continuing extension reserves A and B |
| 12 | | Holder capacity change |

The receipt binds the pool, the exact Claim code and the exact extension
vault. Both vaults reconcile their own live reserve Cells. The signed cap
applies before the rebate, and the receipt independently prices the curve
and accounts for LP and protocol fees.

### Two-owner ordered swaps

The pair deployment spends the pool and extension vault once. Each owner
provides their own two wallet Cells and signs the whole ordered proof.
The receipt applies the first order to the live tick root and the second
to the authenticated intermediate curve state. It authenticates each
operation's fee rate against the same policy revision. It closes both
wallets separately and assigns protocol fees and LP accrual to their own
accounts.

| Slots | Inputs | Outputs |
| --- | --- | --- |
| 0 through 2 | Pool and its two reserves | Continuing pool and reserves |
| 3 | First owner's A wallet | Swap Receipt Type |
| 4 | First owner's B wallet | First owner's A wallet |
| 5 | Second owner's A wallet | First owner's B wallet |
| 6 | Second owner's B wallet | Second owner's A wallet |
| 7 | Extension vault under its authority Lock | Second owner's B wallet |
| 8 | Extension reserve A | Continuing extension vault |
| 9 | Extension reserve B | Continuing extension reserve A |
| 10 | First owner's native capacity funding | Continuing extension reserve B |
| 11 | | First owner's native capacity change |

Each leg must cover its own signed upfront debit. The actual change keeps
the sold Cell's capacity and the same owner Lock. The extension quote applies
the two adjustments in order to each sold-asset reserve. Earlier charges
can fund a later rebate in the same batch. Both orders use a single real
predecessor and a single physical successor for each reserve. The vault
checks all intermediate extension balances and the final signed wallet
payments. The direct Type and the exact child compute the same pair quote.

### Ordered Claim and wallet swaps

The mixed receipt accepts one Claim holder and one wallet owner. The
receipt mode identifies which order uses the Claim. The same bounded curve
checker applies both orders and authenticates the price, tick and pool
liquidity carried into the second order. Each order signs its own amount,
price and upfront debit limits.

| Slots | Inputs | Outputs |
| --- | --- | --- |
| 0 and 1 | Claim vault and backing reserve | Continuing Claim vault and backing reserve |
| 2 | Holder's Claim ticket | Asset purchased by the Claim holder |
| 3 | Pool | Remaining Claim or returned ticket capacity |
| 4 and 5 | Pool reserves A and B | Continuing pool and reserve A |
| 6 | Wallet A | Continuing pool reserve B |
| 7 | Wallet B | Swap Receipt Type |
| 8 and 9 | Extension vault and reserve A | Continuing wallets A and B |
| 10 | Extension reserve B | Claim holder's rebate or a plain Cell for zero |
| 11 | Wallet owner's capacity funding | Continuing extension vault |
| 12 and 13 | | Continuing extension reserves A and B |
| 14 | | Wallet owner's capacity change |

The Claim ticket and its reserve lose the curve gross plus any charge.
The Claim rebate is a separate payment in the sold asset. The wallet
owner funds the full upfront debit and receives any rebate in wallet
change. The extension vault processes the two adjustments in signed
order and checks the actual reserve successors. The direct Type computes
the packed quote within its custody transition. The child deployment
authenticates the exact 49-byte quote against the same transition.
The child's 49-byte reply contains acceptance, two ending reserve balances,
and the upfront debit and rebate for each order.

### Extension reserve management

The extension vault also admits signed funding and withdrawal transactions
that spend the vault, its two reserves, the authority's two asset Cells and
a capacity input. The successor preserves all five typed Cell identities and
capacities. Each wallet balance and corresponding reserve reconcile before
and after, and a management transaction advances the vault revision. The pool
and its protocol fees stay live.

## Exact execution paths

The Type path evaluates the approved adjustment in the continuing vault
Type. In the child path the same vault rules verify custody, authorization
and funding arithmetic. The vault additionally checks the packed quote returned
by the exact child ELF at the frozen CellDep coordinate. Both invoke the same
quote function and compare to the actual transition. The child result uses a
25-byte fixed record with an acceptance flag and three little-endian words.
Both routes still have the ordinary Swap Receipt Type for the curve.

[Matched Developer and Architect node commands](../../ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)
