# Bounded concentrated swap settlement

The swap receipt and concentrated pool Types settle a wallet-funded trade
against the live pool and its two reserve Cells. The
[pool deployment](../concentrated-pool/README.md) pins the receipt Type ELF in
its key. The receipt binds the full pool Type hash, consumed pool OutPoint and
trader's Lock. The ordinary wallet Lock runs over the same transaction.

The receipt selects a direction, an amount mode, a specified amount, an
amount bound and a Q32 square-root price limit. Mode 0 spends up to the specified
amount of A for B and requires the minimum output. Mode 1 does the same from
B to A. Modes 2 and 3 require the specified output in those respective
directions and enforce the maximum input. Remaining funding returns to the
same wallet. The wallet can spend the receipt separately to recover its
capacity in a plain Cell.

The receipt checks the principal and position-fee changes against the
calculated trade. Each step uses the existing price and fee rounding and uses
the current active liquidity to assign fee growth. The pool Type and reserve
Locks independently bind the custody predecessor, successor and exact
balances.

## Transaction proof

The pool and receipt retain their two-coordinate entry witnesses. Put the
swap proof in the `output_type` field of the global witness at
`max(input_count, output_count) + state_output_index`. The standard wallet
Lock includes this trailing witness in its signature. The
[Rust builder](../../finance_client/concentrated_settlement.rs) assembles the
single-pool transaction proof from an index reconstructed at the predecessor
root.
The [tick history SDK](../../finance_client/concentrated_tick_history.rs)
can reconstruct that index from the selected node's confirmed blocks and
return the paired state OutPoint and tip. Use `read_ticks_paginated` with
`ReplayLimits` for a cold scan from the pool's creation. Save that observation
with `TickSnapshot::save_checkpoint` and resume at the current confirmed tip
with `read_ticks_from_checkpoint`. Recovery checks the saved state and root,
replays subsequent transactions, and checks that the final pool Cell is live.
The private-node fixture resumes from disk and checks the index again after
re-inclusion of an identical signed swap on a replacement branch.

For a prefunded batch, supply one `SwapWitness` per trade to `swap_witnesses`
and pass the transaction's input and output counts. It places each pool
entry, receipt entry and proof at its own coordinates and rejects reused
witness slots. Each trade spends its own wallet funding Cell and creates
its own payout and any refund.

The proof consists of one to eight 1,066-byte records. Each record contains an
eight-byte little-endian boundary index, a 513-byte pivot opening, a 513-byte
candidate opening and a 32-byte successor root. An opening contains the
65-byte tick and fourteen 32-byte siblings in leaf-to-root order. A boundary
index of 8,193 represents directional exhaustion and uses a zero-filled
candidate slot in the builder. The verifier authenticates the pivot opening
and the empty subtrees in that direction.

A crossing authenticates the nearest initialized boundary and all intervening
empty subtrees. Its successor root binds the updated outside fee growth at
that boundary. The next record starts from that root. A descending trade
that reaches the exact price of a boundary with no further admissible movement
keeps the right-side liquidity and root. Descending execution from that exact
price crosses into the left side when the remaining amount can move the
price. A tape that ends with executable work remaining fails admission.

## Two orders against one pool

Use receipt modes 4 through 7 for two consecutive trades. Subtract four to
obtain the first order's mode. The receipt fields still encode the first
order's amounts and price limit. The trailing proof begins with an 88-byte
header followed by the first and second ordered tapes.

| Header offset | Field |
| --- | --- |
| 0 | First order's step count as a little-endian `u64` |
| 8 | First order's terminal tick as a little-endian `u64` |
| 16, 24, 32 | Second order's mode, amount and amount limit as little-endian `u64` values |
| 40 | Second order's price limit as a little-endian `u128` |
| 56, 72 | Actual opening wallet amounts of A and B as little-endian `u128` values |

Put the wallet inputs A and B at `state_input + 3` and `state_input + 4`.
Put the final wallet outputs A and B at `state_output + 4` and
`state_output + 5`. A zero balance uses a plain Cell under the same wallet
Lock with no Type and empty data. The receipt compares both opening amounts
with the actual Cells, checks that each order can pay from the wallet
balance at that step, and binds the final payout and reserve balances. The
pool Type requires one revision increment for the complete transaction.

The Rust builder uses `prepare_swap_pair` and `pair_receipt_fields` to
assemble this form. Confirmed-history replay reads the first order from
the receipt and the second from the trailer header, then reconstructs both
transitions against the existing boundaries.

## Two independent owners against one pool

Use mode 16 through 19 in `SwapReceipt`. Subtract 16 to obtain the first
order's mode. The 88-byte paired header still contains the first wallet's
opening balances. Write the second wallet's opening A and B balances at
byte offsets 88 and 104 as little-endian `u128` values, followed by the
two step tapes. Each tape has one to eight steps. The transaction has one
pool predecessor, one final pool revision and the continuing reserve pair.

| Owner | Input offsets from pool input | Output offsets from pool output |
| --- | --- | --- |
| First trader | 3, 4 | 4, 5 |
| Second trader | 5, 6 | 6, 7 |

Each pair is ordered A then B. A zero balance uses an empty untyped Cell
under the corresponding wallet Lock. The receipt binds the first trader.
The verifier derives the distinct second trader's complete Lock hash from
the second pair's first input. It checks all four opening and closing
balances against the exact asset Types in the pool key. The first wallet
closes at the end of the first order. The second order takes the resulting
pool state and spends the second wallet's actual inputs. Additional
fee and change Cells can follow the required coordinates.

With the standard CKB secp256k1 Lock, both traders sign the trailing
proof independently. `prepare_two_owner_swaps` computes the two wallet
results and `two_owner_receipt_fields` builds the receipt. The history
reader replays both orders from the confirmed witness and compares both
sets of wallet outputs with the quote. See the
[CKB signing guide](https://docs.nervos.org/docs/how-tos/how-to-sign-a-tx).

## Pay the second order from first-order proceeds

Select `--entry-action verify_delegated` when deploying a pool that
allows signed settlement on behalf of a second wallet. The pool key
commits the selected receipt ELF. The new entry also accepts the
ordinary single-wallet, two-wallet and range-funding receipts.

Use modes 24 through 27 for the delegated receipt. Subtract 24 for the
first order's mode. Append one little-endian `u64` payment at offset 120
of the two-owner header, followed by the two step tapes. The first
order's output asset must be the second order's input asset. The payment
must be positive and no greater than either the first order's realised
proceeds or the second order's actual gross input. The receipt debits
the payer before closing its ledger, credits the second ledger once,
and then verifies the second debit and both final wallets against the
actual Cells. Both orders use one pool predecessor and one successor.

The delegated receipt requires the exact data-hash CKB SighashAll
program on both wallet input groups. Each group signs the transaction
and the complete trailing proof. A plain Cell under the beneficiary's
Lock can authorize the operation even if that wallet supplies no
tokens. The existing two-owner receipt keeps the balances independent
unless the selected delegated entry and receipt mode explicitly admit
this payment.

`prepare_delegated_pair` calculates the two wallet closures and
`delegated_pair_receipt_fields` encodes the admitted mode. Confirmed
history replay recomputes the payment and both wallet balances from
the witness.

```bash
cargo test --locked -p cellscript --test finance_concentrated_pool \
  same_pool_orders -- --test-threads=1
```

[Paired private-node commands](../../ckb-sdk-builder/README.md#paired-delegated-settlement)

## Forfeit earned credit to the pool surplus

Select `verify_forfeiture` when compiling the receipt Type pinned by a new
pool. Modes 28 through 31 select signed forfeiture for two independently
funded orders. Subtract 28 to obtain the first order's swap mode. The pool
state layout, the two owner pairs and the receipt entry coordinates use the
same layouts as the independent two-owner settlement.

The 144-byte header extends the independent 120-byte header. The following
words are little-endian `u64` values. The first and second tapes follow
the extended header with at most eight records each.

| Offset | Field |
| --- | --- |
| 120 | Forfeiture terms version, exactly 1 |
| 128 | First owner's forfeiture from the first order's output |
| 136 | Second owner's forfeiture from the second order's output |

Both exact CKB SighashAll wallet groups sign the trailing terms. At least
one amount must be positive. Each amount is capped by its own realised
output and applied only to that output asset. The receipt deducts it from
that owner's payout and credits the exact amount to the pool's idle
surplus. The verified reserve Cells retain the tokens. The orders preserve
their normal price limits, fees and independent funding, and the retained
assets add neither principal nor LP fee entitlement.

Use `prepare_forfeiture_pair` to quote the orders, build the tape and derive
both wallet outputs and the successor state. The confirmed tick history
reader recognises the versioned tape and replays the same surplus posting.

## Donations in the ordered transcript

Use receipt modes 8 through 11 when the same wallet donates before the
first order, between the orders, or after the second. Subtract eight to
obtain the first order's mode. Append six little-endian `u64` values to
the 88-byte header before writing the step tapes.

| Header offset | Donation amounts |
| --- | --- |
| 88, 96 | A and B before the first order |
| 104, 112 | A and B between the orders |
| 120, 128 | A and B after the second order |

A zero pair skips that stage. Use modes 4 through 7 when all six
amounts are zero. Each nonzero donation spends the wallet balance at that
stage, adds the amount to the corresponding position fee inventory and
increments the pool's Q64 fee growth using the active liquidity at that
point. Crossing proofs incorporate the resulting growth when they update
each tick. The full transaction still consumes one pool and two reserve
predecessors and writes one final successor of each. The Rust builder and
history reader use the same three-stage donation schedule as the receipt.

## Swap and fund an existing position

Select `verify` for the swap Type and `verify_funding` from the same package
for the funding Type. Deploy both as Data2 scripts. The pool deployment
commits to the funding code digest and then the swap code digest, starting
from the digest of the exact asset, reserve, state Lock and position code.
The 136-byte `RangeSwapReceipt` uses modes 12 through 15. Subtract 12 to
obtain the order mode. The companion 104-byte `RangeFundingReceipt` uses
mode 16. Both receipts bind the genuine pool predecessor OutPoint and the
same wallet. Their owner can recover the Cell capacity through the usual
owner-locked receipt spend.

| Relative index | Input | Output |
| --- | --- | --- |
| 0–2 | Pool and two reserves | Continuing pool and two reserves |
| 3 | Owned position | Continuing position |
| 4 | Wallet A | Range swap receipt |
| 5 | Wallet B | Range funding receipt |
| 6–7 | Optional fee inputs | Wallet A and B |

Put the funding entry witness at `state_output + 5`. The swap and funding
Types read the same signed trailing witness. The proof begins with a
184-byte header in little-endian order. The header carries the specified
amount, amount bound, price limit, opening balances, withdrawal and deposit
liquidity, and the intermediate tick, price, active liquidity, tick root
and fee growth. A nonzero withdrawal adds a 1,364-byte funding record
before the required deposit record. The one-to-eight swap step records
follow. A funding record contains both principal amounts, the resulting
active liquidity and tick root, the position's fee and liquidity fields,
and the two authenticated tick updates.

The swap Type derives the intermediate state and checks the closing
wallet and custody amounts. The funding Type independently authenticates
the tick changes, position liquidity and accrued fees before each
funding operation. Both require the exact companion Type with matching
coordinates. A later deposit cannot pay for an earlier trade, and an
earlier withdrawal can supply the principal for it. The transaction has
one real successor of the pool and the position. The
[range settlement SDK](../../finance_client/concentrated_range_settlement.rs)
builds the signed tape and the [history reader](../../finance_client/concentrated_tick_history.rs)
replays the ordered transitions from committed transaction bytes.

### One receipt Type

A fresh deployment can select `verify_unified` as the swap entry. It runs the
same funding check in the swap receipt invocation and authenticates the same
signed tape. The deployment commitment uses that executable's hash for both
the swap and funding digests. The pool and position Types still bind the
receipt against that exact commitment. The receipt remains at
`state_output + 4`, and wallet outputs A and B move to `state_output + 5`
and `state_output + 6`. The position witness and the trailing proof retain
their original coordinate rules. The wallet recovers the combined receipt's
capacity under the same owner Lock and refund predicate.

The [SDK comparison fixture](../../ckb-sdk-builder/README.md#comparing-the-range-receipt-types)
uses new deployments with the same wallet keys, spend limits and settlement
inputs. The Developer default checks each deployment from locked source.
The Architect option independently admits the same executables. Run both
options for each receipt architecture when qualifying a change.

## Fund a swap with a backed Claim

The optional `verify_claim_funding` receipt entry adds modes 32 through 35.
They select the ordinary directional exact-input and exact-output order
and carry one authenticated tick tape. The deployed receipt pins the
`verify_range` artifact of the [Claim package](../claims/README.md#claim-funded-concentrated-swaps).
The pool deployment pins that receipt as its swap verifier.

The receipt checks the original Claim holder, the matching vault and the
decrease in vault supply against the actual gross amount. It checks the
actual bought asset and payout under the holder's Lock. The Claim Type
independently checks the holder's signing Lock, reserve movements and
residual Claim or capacity refund. The pool verifies the swap price,
authenticated crossings, principal and LP fee growth. Each input set
belongs to one funded order. Two such input sets can settle in the same
transaction across distinct pools and vaults.

[Node fixture and assurance](../../ckb-sdk-builder/README.md#atomic-claim-funded-concentrated-swaps)

## Governed LP swap fees

The `verify_governed` receipt selects modes 36 through 39 for A-to-B
and B-to-A exact input followed by the two exact-output variants.
Its witness tape starts with two little-endian `u64` words for the
policy revision and applied fee in basis points. The ordinary
authenticated tick tape follows. The selected receipt checks both
words against the pool's live [fee policy](../concentrated-fee-policy/README.md)
and runs the same tick and wallet accounting used by fixed-rate swaps.

Each step accrues its integer fee to the active LP positions. Pool
principal and the actual payout are reconciled against the signed
wallet and reserve Cells. Protocol, extension, claim and idle surplus
balances stay in their existing scopes.

## Protocol share and collection receipts

The `verify_treasury` entry uses modes 40 through 43 for the four
direction and amount combinations. Its proof uses the governed
revision and fee words followed by a third little-endian word for
the protocol share in basis points. All three words must match the
live policy dependency. At each step, the protocol receives
`floor(step_fee * share_bps / 10000)`. The remaining fee accrues
to the active range as LP inventory and Q64 growth.

Mode 44 selects a protocol collection. The two `u64` order words
are the amounts of A and B to collect and the price word is zero.
The receipt reads the live policy's beneficiary and verifies a
standard CKB signing input owned by that beneficiary. The next two
Cells after the receipt pay the actual assets, or return empty
Cells for zero amounts. The receipt checks the decreases in protocol
balances and preserves the rest of the pool state.

### Backed Claim collection receipt

`verify_treasury_claims` adds mode 45 alongside the existing governed
swaps and wallet collection. Mode 45 uses the same two collection amounts,
zero price word, fee policy and beneficiary signature as mode 44. It
requires the pool and reserve siblings at inputs and outputs 0 through 2
and the receipt at output 3. The [Claim deposit outputs](../claims/README.md#protocol-fee-reserve-deposits)
follow the receipt. The deployment pins the exact Claim Type code. The
receipt and the receiving Claim vaults check both nonzero amounts
against the actual reserve deltas. The pool and reserve Scripts apply the
existing accounting and custody requirements.

## Independent protocol treasury receipts

The `verify_external_treasury` entry uses modes 48 through 51 and the same
policy proof and integer fee equations as modes 40 through 43. The pool
reserve receives principal and the LP share. The sold asset's protocol
share enters the [independent vault](../concentrated-fee-vault/README.md).
The same positive-fee transaction consumes and replaces the vault and its
two reserve Cells. A zero share can leave those three Cells live.
Collection runs under the vault Type.

## Separately backed extension charges and rebates

The opt-in `verify_treasury_extension` entry uses receipt modes 52 through
55 for the four direction and amount combinations. It deducts the same
gross input from the authenticated curve, accrues the same per-step LP and
protocol portions, and binds the same payout and price limits. A separate
extension vault settles the additional wallet charge or funded rebate.
Mode 44 still collects the protocol beneficiary's wallet payment.

The signed step tape starts with the existing fee-policy revision, rate and
protocol-share words, followed by a 32-byte extension command, the actual
gross input as `u64` and the unchanged step proof. The swap verifier checks
the declared gross against the curve, authenticates the exact vault Type and
binds the sold and bought wallet Cells. The [extension verifier](../concentrated-extension/README.md)
checks the signed aggregate debit, granted amounts and real reserve movements.

## Verification

```sh
cargo test --locked -p cellscript --test finance_concentrated_pool -- --nocapture
cargo test --locked -p cellscript --test finance_concentrated_tick_index
cargo test --locked -p cellscript --test finance_concentrated_swaps
cargo test --locked -p cellscript --test finance_concentrated_pool \
  compare_unified_and_split_range_receipts -- --ignored --nocapture
```

The pool fixture assembles real signed CKB transactions and independently
checks the frozen package artifacts. The [implementation record](../../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md)
tracks measured execution and the remaining integration work.


## Claim-funded extension settlement

`verify_claim_extension` authenticates the same concentrated curve, LP
and treasury accounting as a wallet-funded extension swap. In Claim-funded
modes 56 through 59 it binds the exact Claim and extension deployments to
the signed upfront debit, bought asset and Claim holder.
[Reserve movements and transaction coordinates](../concentrated-extension/README.md#claim-funded-swaps)


## Ordered two-owner extension settlement

`verify_extension_pair` admits modes 60 through 63. One pool successor
records two authenticated curve transitions. Each order uses its own
amount and price limits, scoped policy rate and signed aggregate debit cap.
The receipt binds both separate wallet balances and the exact extension vault.
[Settlement layout and reserve rules](../concentrated-extension/README.md#two-owner-ordered-swaps)

## Four-owner ordered settlement

The `verify_ordered_batch` entry admits up to four distinct signing
wallets, eight operations and sixteen total curve steps against one
fixed-fee pool. A swap uses at most eight steps and may use either amount
mode. The other operations donate to active liquidity, pay an identified
wallet, or forfeit a positive asset credit to the pool's idle surplus.
The same wallet may participate multiple times. A debit checks the
current balance before applying its posting.

The transaction spends the pool and its reserves at inputs 0 through 2.
It brings one A and one B Cell for each wallet. An empty untyped Cell
represents a zero balance and preserves its capacity. The last input
provides capacity under the first wallet's Lock. The outputs contain the
continuing pool and reserves, the exact receipt, each wallet's separate
balances and the capacity change. Each holder uses the profile's
standard signing Lock and signs the same trailing witness.

The receipt uses mode 72. Its ordinary amount fields carry the wallet
and operation counts. The witness begins with `CSBATCH1`, followed by
two little-endian `u128` opening balances per wallet. The receipt checks
each opening against the actual A and B input Cells. Each 96-byte
operation contains its kind, owner index, selector, recipient index,
amount and bound as six `u64` words. Its remaining fields are the
`u128` price limit and four `u64` words for the closing tick, step
count, filled gross and paid output. The verifier rederives the signed
fills from the appended curve steps. Unused fields are zero.

The wallet ledger can reuse a previous payment or trade output as
a logical balance. The physical transaction spends only live input
Cells and creates a single pool successor. Payments debit the signing
owner and credit the selected recipient. Forfeiture can use the
owner's positive balance above its opening for that asset. Claim,
and position operations have separate receipt profiles. Cross-pool
wallet settlement uses the shared transcript below.

## Multi-pool ordered settlement

The mode 73 profile shares one ordered transcript across up to three
fixed-fee pools, four distinct asset Types and four signing wallets.
It admits at most eight operations, eight curve steps per swap and
sixteen curve steps in total. All pools have the same network and
receipt deployment. Each contributes one live state and two reserves
and creates one state successor, two reserve successors and a receipt.
Each receipt binds its pool Type and exact predecessor OutPoint.

The `CSBATCH2` header contains the pool and asset counts, the full
asset Type hashes, and the two asset indices for each pool. A matrix
of little-endian `u128` opening balances follows in wallet and asset
order. The 104-byte rows extend mode 72 with a pool index. Payment
rows use zero in that field and select an asset from the shared table.
The signed tape appears in the witness at the output count. The two
pool coordinates in each state input's own witness retain the normal
Pool Type ABI.

Both receipt entrypoints authenticate every peer and verify the full
wallet ledger in transaction order. `verify_multi_batch` executes the
curve for the receipt's own pool. The actual peer receipts establish
the other fills. `verify_multi_batch_replay` also repeats each peer's
curve computation. Both bind signer Locks, pool and reserve
successors, order limits, wallet capacities, and actual opening and
closing amounts. One wallet can spend an earlier credit in a different
pool. Every intermediate debit checks the balance at its position in
the tape. The SDK recovers each updated tick index from the committed
transcript and that pool's own predecessor.

[Paired node acceptance](../../ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

## Claim redemption in the multi-pool ledger

The mode 74 entrypoints use the `CSBATCH3` transcript. Its 32-byte
header adds a Claim count after the asset count. After the asset
table and per-pool asset pairs, each Claim has two signed `u64`
coordinates for the wallet and asset. The opening wallet balances,
operation rows and curve steps follow. Operation kind 4 releases
underlying assets from a selected Claim into the holder's balance
at the row's position in the tape. Later operations can use that
credit. The ordinary pool selector and unused fields are zero.

Each of the one or two Claims adds a vault, its live reserve and
one ticket after the wallet input Cells. The corresponding outputs
contain the continuing vault and reserve, and the residual ticket
or a full capacity refund. The capacity sponsor remains last. The
ordinary pool and Claim witness coordinates continue to select
their real input and output Cells.

The exact Claim deployment verifies the physical supply, reserve
and ticket changes, the ordered wallet postings, and each affected
pool's actual reserve deltas. Each pool receipt binds the Claim
deployment and verifies the same wallet and Claim statement.
`verify_multi_claim_batch` checks its own pool curve.
`verify_multi_claim_batch_replay` also checks the peer curves.
Both accept the same bounds and require every peer.

[Claim custody and capacity](../claims/README.md#claim-redemption-in-a-concentrated-batch) ·
[Paired node acceptance](../../ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

## Position funding in the multi-pool ledger

Mode 75 uses a `CSBATCH4` tape. The header adds a Position count. Each
Position lane binds an owner and a pool. The tape also carries the five
component code hashes used with the executing swap receipt code to
reconstruct the deployment committed by the spent pool.

Operations 5 and 6 add and remove liquidity respectively. Each operation
names the Position lane, specifies the liquidity delta and posts its exact
principal amounts. A funding record follows the tape's common operation
table in execution order. It carries the paired tick update and resulting
Position balance. Swaps use the resulting price, liquidity and tick root
of the preceding operation on that pool.

Every participating wallet must fund a debit at the row where it occurs.
Claim redemptions, swap proceeds and liquidity withdrawals credit the
specified owner in that same order. Existing pool, reserve, Claim and
Position Script groups authenticate the corresponding live Cells and
their final successors.

`verify_multi_position_batch` checks curve and funding proofs for the
receipt's own pool. `verify_multi_position_batch_replay` checks those
proofs for every pool in each receipt. Both entries authenticate all
peer receipts and enforce the same shared wallet and custody ledger.
[Position Type](../concentrated-position/README.md)
