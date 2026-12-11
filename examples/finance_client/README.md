# Bounded finance client

These application helpers use the ordinary protocol packages in
[`../finance`](../finance/README.md). They are public source examples, with
generated Cell-data and entry-witness encoders, checked ProtocolBundle
construction, the existing CKB adapter and upstream secp signing. They do not
replace those encoders, the on-chain verifiers or node validation.

`quote.rs` owns the admitted numerical domain and pure quotations:

- `initialise`, `deposit` and `withdraw` account for the permanently locked
  1000-share minimum, proportional mint/burn and unused asset refunds.
- `swap_exact_in` and `swap_exact_out` handle both directions. Exact output
  returns only the desired amount, caps actual input and identifies the unused
  input and output rounding retained by the pool.
- `route_exact_in` and `route_exact_out` accept exactly two `RouteLeg`s. Each
  includes its full pool and asset identities, direction and resolved state.
  Duplicate pools and disconnected asset paths reject. Intermediate amounts
  agree exactly; exact output is quoted backward from the last pool.
- `order_entitlement` and `fill_order` use the cumulative ceiling rule. An
  overpayment is a donation, not credit against a subsequent fill. Zero
  entitlement increments reject, including terminal dust.

[`concentrated_pool.rs`](concentrated_pool.rs) derives pool Type identity from
the complete creation input, state output index and canonical configuration.
It verifies the state key and exact Type and Lock of a live Cell candidate,
then reads the fixed fee, tick spacing, revision and occupied capacity. Query
the intended chain for the live Cell before using this result.

[`concentrated_positions.rs`](concentrated_positions.rs) quotes principal and
position fees from a supplied snapshot. The Q32 principal quote rounds
deposits up and withdrawals down. The Q64 fee quote uses the lower-inclusive,
upper-exclusive range, carries fractional accrual between collections and
tracks inactive donations as idle surplus. These calculations run off-chain.

[`concentrated_swaps.rs`](concentrated_swaps.rs) quotes across the ordered
initialized ticks in a supplied snapshot. It tracks rounded input and output,
the next active liquidity, principal balances, fees and fee growth at each
crossing. An exact-output quote must deliver the full requested amount within
the input cap. The stop reason identifies limit price, step budget, depleted
liquidity and amounts too small to move the encoded price. The quote stops at
liquidity gaps. At an exact tick, the start snapshot uses the liquidity on the
right. Leftward traversal applies the crossing when a step actually leaves
the boundary.

[`concentrated_tick_index.rs`](concentrated_tick_index.rs) reconstructs
the existing sparse root from the full pool Type Script hash and a complete
set of initialized ticks. It compares the computed root with the one
decoded from the selected pool Cell. It returns the ordered ticks for
quoting and constructs directional nearest-boundary or exhaustion paths.
The router checks the index's pool identity and root against the selected
snapshot before quoting. Callers still need to obtain the live predecessor
and its tick data from the same chain observation.

The SDK tests compare all 8,193 tick prices and 104 accepted swap-step vectors
with the independent model shared by the CKB-VM arithmetic suite. The
multi-step tests cover both directions and amount modes across two tick
pages. A three-step fixture quotes 4,864 gross input, 4,752 output and 16
fee units at 30 basis points. The complete transaction path for concentrated
swaps remains a separate roadmap item.

[`settlement_batch.rs`](settlement_batch.rs) replays up to 32 ordered
constant-product operations from market and wallet snapshots. Each step uses
the previous result for that pool. The ledger records unsigned debit or
credit magnitudes by full owner and currency Script hash. It applies each
debit against the same wallet's available balance. Prior proceeds can fund a
later step. LP issuance and burn follow the supply changes returned by the
existing deposit and withdrawal quotes. The final reconciliation compares
all supplied market states and wallet balances in the batch scope. The
existing signed two-pool route cases use it to reconcile actual pool,
reserve and wallet output bytes for exact input and exact output. Liquidity
changes and repeated use of a pool have independent model coverage in the
client suite.

[`price_history.rs`](price_history.rs) estimates time-weighted price, signed
tick and active liquidity from a caller-supplied history. Each observation
stores a linear Q32 price, sequence, timestamp, source and active liquidity.
Consumers using concentrated pool sqrt-prices square the Q32 sqrt-price
and divide by \(2^{32}\) before constructing an observation. Samples use one
caller-selected time scale. The 256-record ceiling bounds query work and
the ring evicts the oldest records. The final observation at a timestamp
governs the following interval. Quotes use a half-open window, round price
and liquidity down, and round signed tick toward negative infinity. The
result includes both endpoint observations and the supplied snapshot
identity. Sequence gaps at append, insufficient lookback, stale coverage,
sampling gaps and zero-liquidity intervals have distinct outcomes. A query
uses the caller's explicit coverage watermark and freshness thresholds.
The BigInt suite compares 820 distinct windows with a per-time-unit model.

[`PriceHistoryStore`](price_history_cache.rs) resumes price history for both
constant-product and concentrated pools. Open the store with its dedicated
private writer key and pass a `HistoryReplay` with the selected tip,
retained observation count and maximum packed blocks to fetch. The store
binds each saved prefix to the network, exact pool and state Lock, creation
coordinates, and retained depth. Concentrated prefixes also bind the pool key
and generated state layout. The store checks the saved anchor against the
selected node and verifies the packed-block suffix and median-time continuity.
It keeps eight authenticated checkpoints per scope. A replaced or damaged
prefix falls back to an older canonical checkpoint, or to a cold replay
within the caller's budget.

[`pool_history.rs`](pool_history.rs) reconstructs constant-product price
history from the pool's committed creation OutPoint through a selected CKB
block. Each revision must spend the previous state and retain the exact Type
and Lock. The reader checks block ancestry, transaction commitments, state
revision and the committed pool configuration. It uses the selected node's
canonical block median time in milliseconds. The newest state at a shared
median time applies to the next nonempty interval.

The SDK weights the Q32 reserve ratio B per A and integer geometric reserve
depth over a half-open window. The result carries the chain and pool identities,
the selected tip and the first and last contributing state OutPoints and block
hashes. The uncached entry retains up to 256 observations and replays at most
4,096 blocks from creation. The cached entry uses the caller's block budget,
including the authenticated anchor, and supports continuation beyond the
uncached history limit. Replay uses one packed block read and one median-time
read per height, plus genesis and canonical tip checks.
Missing blocks, incomplete windows and stale coverage produce explicit
errors. This query uses the selected node's observations. An on-chain
consumer would need its own committed history and freshness proof.

[`concentrated_history.rs`](concentrated_history.rs) follows the same
bounded chain replay for the concentrated pool. It reads the square-root
price, tick offset, active liquidity and tick root from the deployed
artifact's fixed Cell layout. Each sample retains its OutPoint, block
and revision. The query squares the Q32 square-root price and divides by
\(2^{32}\) before weighting each interval. The tick uses the signed offset
from 4,096 and active liquidity comes directly from the state. A price
window that includes time with zero active liquidity returns `NoLiquidity`,
including after a donation to idle reserves. The result binds both endpoint
samples and the selected tip. A replacement branch requires a new replay.
[CKB RPC median time](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/rpc/src/module/chain.rs#L1415-L1448)

The [A-for-B wallet consumer](price_consumer.rs) binds a price window to the
chain, pool, ordered asset pair, selected block and latest state OutPoint.
It checks window age against the wallet clock and checks tip lag against the
node's median-time coverage. Cadence, contributing segment count and mean
geometric reserve depth have independent thresholds. For a checked Q32
price \(p\), input \(x\), and maximum discount \(d\) in basis points, the
minimum output is \(\lceil x p (10000-d)/(2^{32}10000)\rceil\). The window
and depth thresholds express a wallet policy. A sufficiently capitalized
trader can still influence the sampled price.

For concentrated pools, `check_concentrated` prices a confirmed exact-input
or exact-output quote using its current pool OutPoint, tick root and ordered
asset pair. The reverse quote integrates the reciprocal of each encoded
square-root price squared in Q32. The quote retains chain and sample
provenance and checks the window's minimum mean active liquidity. The
wallet uses the returned `Amount` to raise the minimum output or lower the
maximum input in the existing swap receipt. Check the selected tip and
resolve the live inputs before signing. An advanced tip requires a fresh
history and swap quote.
[Paired node fixture](../ckb-sdk-builder/README.md#comparing-the-range-receipt-types)

[`route_search.rs`](route_search.rs) searches simple currency paths across
supplied snapshots of constant-product and concentrated pools. The search
accepts up to 256 pools, four hops and a caller-specified exploration budget
up to 1,024 paths. It reports when that budget truncates the search. Quotes
carry the supplied chain and reference block, the chosen predecessor
OutPoints, and tick roots for concentrated legs. Exact-output paths quote
backward, and both modes require each intermediate amount to be consumed
by the following leg. A multi-hop exact-input path also spends the
entire input specified for that path. The rank uses output net of
estimated network fees, or input plus estimated network fees. At
equal fee-adjusted output, exact-input routes favor lower net input.
The caller supplies the conversion rate. Occupied capacity, witness bytes
and cycles have separate quote budgets. Incomplete snapshots, tick indexes
from a different pool or root, and unsupported extension configurations
are returned as named unavailable entries. The routine works on the supplied
snapshot set.

`discover_split` quotes two simple paths between the same currencies.
Each path may use up to four pools. The paths must use distinct pool
predecessors, and each intermediate amount must match the next leg's input.
The same-pair `discover_direct_split` entry searches just one leg per path.
Both entries check the aggregate amount limit, charge shared transaction
costs once and add the per-leg costs before comparing fee-adjusted amounts.
The flexible search caps path discovery at 256 extensions. Both entries
use at most 256 amount partitions and 1,024 pair-and-partition evaluations.
The result flags a truncated graph search, a sampled grid and an exhausted
evaluation budget separately. Each leg carries its exact predecessor and
the plan carries the common source snapshot.

The [private-node split fixture](../ckb-sdk-builder/README.md#atomic-split-routes)
materializes both amount modes through the existing constant-product
pool policies. Its shared `RoutePlan` view checks a single path or two
disjoint paths before the builder recomputes each swap from the observed
pool Cells. The fixture executes direct splits, a direct leg alongside a
two-hop path and two pool-disjoint two-hop paths. It also commits a separate
single-path quote. Each settlement is one holder-signed transaction with a
single funding change output and exact remaining asset balances.
The [mixed-model fixture](../ckb-sdk-builder/README.md#mixed-constant-product-and-concentrated-routes)
composes one constant-product leg and one concentrated leg in either order.
The concentrated leg uses the authenticated tick history, a live wallet
funding Cell and its original receipt. The [mixed split fixture](../ckb-sdk-builder/README.md#split-paths-through-constant-product-and-concentrated-pools)
settles two such paths with separate funding Cells for the two receipts.
Both builders reconcile the holder's intermediate balance and verify the
confirmed pool successors.

The [inventory route snapshot](inventory_route.rs) admits the linear
inventory profile as a standalone quote. It decodes the book and
configuration with the controller's metadata and checks the live
principal, fee, rebate and authority Cells. Quote amounts carry the
gross debit and purchased output. The pricing record also carries the
unused budget, fees, rebate and exact policy coordinates. Ranking uses
the rebate when calculating the net debit after admission under the
original gross cap. The inventory controller has fourteen fixed input
roles, so these quotes require standalone settlement.

For the return-delta and shared-LP controllers, use
`InventorySnapshot::inspect_profile` with the admitted controller hash
and compiled metadata. The SDK checks the generated witness parameters
and decodes the appropriate configuration layout. Pass the separate
sold-asset and bought-asset adjustments through `InventoryEffects` to
`indexed_pool_with_effects` or `quote_with_effects`. The quote checks
each phase's permission, amount cap and asset-specific vault. Exact-output
quotes use the final wallet receipt after the bought-asset adjustment.
The pricing record carries both vault OutPoints, the authority and
configuration OutPoints, and the selected controller and callback hashes.
[Live return-delta fixtures](../ckb-sdk-builder/README.md#inventory-return-delta-permissions)

For a concentrated pool with governed rates,
[`FeePolicyDeployment::discover`](concentrated_fee_quotes.rs) looks up the
complete policy Type hash committed in the admitted pool key. Supply the
deployed executable Cell and its metadata. The shared Cell index
selects the current policy on the confirmed branch. The reader checks
the code hash, governor Lock, network, both rates against the pool
ceiling, and the beneficiary and share for treasury policies.

Read the pool and tick state at `FeePolicyQuote::origin` and pass the
authenticated snapshot to `FeePolicyQuote::route_book`. Register its
`indexed_pool` with route discovery. A governed leg uses the settlement
planner and carries the base or exact-output rate, policy revision,
state and executable OutPoints, actual debit and credit, and custody
accounting. For exact input the original gross limit stays in the order
and the quote reports the debit at the price limit.

Register pools with an admitted standalone governed or treasury swap
receipt. Governed legs compete with ordinary paths. Mixed and split
settlement need receipts that bind each leg's policy and custody.
A standalone builder can use `FeePolicyQuote::price` directly.
Attach the selected policy dependency and call `freshness` before
signing. A policy update can spend the quoted dependency while the pool
OutPoint stays live.
[Governed fee fixture](../ckb-sdk-builder/README.md#governed-concentrated-fees)

[Single-swap extension discovery](concentrated_extension_quotes.rs) reads
the unique live vault for the admitted pool and extension executable. It
opens both sibling reserves through the scoped Cell index and checks
their generated data layouts, asset Types, Reserve Locks and backing.
The snapshot retains the vault revision and the executable and child
OutPoints at the same confirmed tip as the fee policy and tick state.

Use `GovernedBook::with_extension` with the discovered vault and the
agreed `ExtensionOffer`. The offer specifies the trader, available
sold-asset funding, the upfront debit cap and an adjustment. The order
retains its own pool input or output limits. The route reports the
upfront debit before any rebate, ranks by net spend and checks the
adjustment against the live caps and sold-asset reserve. Wallet
settlement returns unused funding and rebate together. Claim
settlement reduces the live backing by the upfront debit and pays any
rebate separately. Resolve the selected Cells and recheck freshness
before signing. [Wallet and Claim fixtures](../ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

Use the [ordered extension quote](concentrated_pair_quotes.rs) for two
orders sharing an admitted pool and vault. It accepts two separately
funded wallets or a wallet and an authenticated Claim in either order.
Supply the confirmed tick and policy reads together with the live pool
and funding Cells. The quote selects each order's rate and returns the
proof, ordered input OutPoints, dependency and custody balances after
the first and second trades. Only the sold asset's preceding vault
balance can fund a rebate. Before signing, verify the candidate spends
the quoted Cells and resolve their data and dependencies again at the
same confirmed tip.

The [multi-pool ledger quote](concentrated_multi_batch_quotes.rs) resolves
all pool, wallet, Claim and Position openings at one confirmed tip for
the selected exact deployment. Construct the batch from its quoted
input order and tape. Before signing, check the candidate's inputs,
executable dependencies and witness against the quote, and check the
live Cells again. When the tip advances, quote the original operations
again against the current openings.


[`route_quote_rpc.rs`](route_quote_rpc.rs) checks the quote's genesis and
exact tip coordinates and compares the observed OutPoints, Cell outputs and
data with the node's transaction-pool view. It rechecks the tip after the
input reads. A same-tip spend, changed Cell bytes and a replaced tip have
distinct results. The split fixture uses this check before building and
again on every materialized input before signing. Requoting reconciles the
index with the new node tip and preserves the requested maximum input
and exact output.

[`cell_index.rs`](cell_index.rs) reconstructs matching live Cells from
ordered CKB blocks. It preserves the full Cell bytes, OutPoint and creation
block, supports exact Script identity or Type code filters, and reverses
changes in transaction order when following a replacement branch.
[`cell_index_rpc.rs`](cell_index_rpc.rs) uses the existing CKB RPC client to
select a tip and fetch its exact ancestry by block hash. Missing blocks,
fetch ceilings and retained-journal limits have explicit errors. A failed
branch update preserves the previous index. Applications can rebuild from
genesis by advancing through bounded block ranges. [CKB block structure](https://docs.nervos.org/docs/tech-explanation/block)

The index suite switches branches through a local RPC fixture and matches
a clean rebuild. The concentrated-pool suite reconstructs both pools from
the exact bytes of its signed VM transactions.

[`cell_index_checkpoint.rs`](cell_index_checkpoint.rs) persists a scoped
snapshot of the live Cells, block coordinates and retained rollback history.
One writer atomically replaces the checkpoint after synchronization succeeds.
Resume supplies the expected genesis, Script filters and rollback depth.
The reader checks the format, checksum and rollback records and accepts files
up to 16 MiB. Select a fresh node tip after loading the cache. A fork older
than the retained ancestor requires a rebuild from node data.

For unattended recovery, open a
[`CheckpointStore`](cell_index_recovery.rs) with an application-owned key
path outside the cache directory. Then call `sync_node_tip` with a fresh
`CellIndex` defining the expected genesis, filters and rollback depth.
The store keeps up to eight snapshots per canonical scope. Each snapshot
authenticates the complete live set and the undo journal with HMAC-SHA-256.
Keep the private key accessible to the writer and its restart processes.
An ordinary checksum export can still be exchanged with callers of
`load_checkpoint`. Automatic recovery starts from an authenticated
checkpoint or a clean replay.

The reader follows exact packed CKB blocks to a retained ancestor and checks
the header's transaction commitment. A replacement branch can roll back a
checkpoint if its journal retains the common ancestor. A damaged candidate
or an unavailable ancestor triggers fallback to an older candidate or the
bounded clean replay. The replay limit applies to each checkpoint attempt
and to the cold scan. Choose a limit that covers the application's history.
The SDK reports the chosen checkpoint, fetched blocks, rejected candidates
and whether it wrote a new snapshot. A changed node tip returns an error before
any new snapshot is published. Quote construction still resolves the exact
live predecessors, and transaction builders check freshness before signing.

The [private-node operations fixture](../ckb-sdk-builder/README.md#finance-cell-index-restart)
starts separate observer processes for inclusion, rollback and reinclusion,
and compares the pool state, reserves and LP Cells against a clean replay.
The split-route fixture uses the same store to discover the live pool
successor after a competing swap.

### Discover concentrated pools by key

[`CatalogDeployment::discover`](concentrated_pool_catalog.rs) takes the
deployed pool Type and Lock code hashes, matching pool metadata, and the
complete keys the client admits. A key binds the chain, both asset Scripts,
settlement deployment, fee policy and tick spacing. The query finds every
live pool with an admitted key up to the requested pool limit. Distinct
genesis origins may share a key, so select the exact returned Type before
approving a trade.

The discovery result includes a confirmed tip, the creation OutPoint and
block for each pool, its live state and both sibling reserves, and the
decoded balances. Set separate block limits for index recovery and origin
lookup. The lookup follows the selected branch and derives each genesis
Type from the confirmed seed input, output slot and key. Exceeding either
limit returns an error. For an older pool with provenance you already
hold, pass its [`PoolSource`](pool_history.rs) directly to tick replay.

Pass the previous `Catalog` to `CatalogDeployment::refresh` to reuse
creation records at or before a block still retained on both verified
branches. For a new pool or an origin beyond that proof, refresh uses the
same bounded origin lookup as discovery. Both paths check the current
state, reserve Cells and selected tip. Read the immutable snapshot through
`Catalog::origin()` and `Catalog::pools()`.

Use the returned source and key with
[`read_ticks_paginated`](concentrated_tick_history.rs) at the catalog tip.
After matching the authenticated tick state to the discovered Cells, pass
them to the quote builder. The quote path then rechecks funding, code and
pool freshness before signing. Discovery supplies state and provenance.
The selected fee and extension quote modules price each admitted policy.

[`FeeClaimDeployment`](fee_claims.rs) discovers the live protocol or
extension treasury for an admitted pool. Supply the exact pool, state and
vault Scripts, ordered asset identities, recipient and fee terms, and the
fixed layouts from the selected compiler metadata. The query returns the
selected block, pool and state OutPoints, both sibling vaults and their
creation blocks, fee amounts, occupied capacity and the committed transcript.
Native liability is backed by shannons above occupied capacity. A typed
vault binds the full asset Script and its exact amount.

Use `after_payout` to check the exact claimant Lock and requested payout
against the discovered balances. Extension swaps use `quote_adjustment`
to check the deployment's charge and rebate limits, the live sold-asset
vault and the user's gross debit cap. Call `freshness` before signing to
recheck the tip and actual predecessor bytes. The existing transaction
builder supplies funding and outputs under the deployed collection rules.
[Pinned-node fee fixtures](../ckb-sdk-builder/README.md#governed-protocol-fees-on-the-pinned-node)

For concentrated tick state, call `concentrated_tick_history::cache::read_ticks_cached`
with a reusable cache root and a `ReplayLimits` budget. The [tick cache](concentrated_tick_cache.rs)
selects checkpoints by canonical tip within the exact network and pool
scope. It reconstructs the committed tick root and replays the suffix in
bounded windows. The result still requires the confirmed live pool Cell
at the selected tip. Invalid files and replaced branch checkpoints can
fall back to an older valid snapshot or a bounded replay from creation.
The recovery record identifies the selected checkpoint and skipped candidates.

[`PositionFeeDeployment`](concentrated_position_fees.rs) quotes fees for
one exact concentrated Position Type at a confirmed node tip. Supply the
admitted pool, the generated layouts and the deployment's tick contracts.
The reader joins the pool state, its two sibling reserves and the Position
with the tick snapshot authenticated against that pool's committed root.
The quote retains all four OutPoints and creation coordinates, the accrued
whole amounts, fractional Q64 carry and the canonical two-opening proof.

Use `collection` to request a full or partial payout, including a one-sided
payout. A zero payout can record accrual with no reserve debit. An
overcollection returns an error. A retired Position uses its carried fees
even when the underlying ticks have been removed. Recheck all predecessors
with `freshness` before passing the proof and generated entry witnesses
to the existing signed builder.
[Pinned Position fee fixture](../ckb-sdk-builder/README.md#comparing-the-range-receipt-types)

[`share_portfolio.rs`](share_portfolio.rs) reads ordinary constant-product
LP Cells for an exact pool and owner Lock. A subscription compares complete
wallet snapshots at selected node tips. A holding carries its exact
OutPoint, creation block and amount. When the same signed output is
reconfirmed in a different block, the next observed change removes the
old creation coordinates and adds the new ones. If the previous tip is
no longer retained, the subscription reports that it cannot establish
continuity. Updates are off-chain and best-effort between polls. An
application stops observing by dropping its subscription state.

[`concentrated_position_watch.rs`](concentrated_position_watch.rs) follows one
exact Position Type and pool across selected block tips. It checks the
indexed state against the selected artifact's generated Position layout,
including the pool and owner Lock binding. Each update carries the previous
and current state, their block coordinates and the availability of the
previous tip on the selected branch. Consumers can distinguish a business
successor from an observation that changed after a reorganisation. The
signed range-position fixture covers issuance, transfer, fee settlement,
closure, rollback and re-inclusion.

#### Subscribe to concentrated Positions

Use `PositionSubscriptions::new` with the genesis hash, the admitted
Position artifact's compile metadata, and the exact Position Type scripts
and pool hashes. The index scope supports up to 64 Positions. Register up
to 64 local subscribers with `subscribe(id, script_hash(&position))`.
Several subscriber IDs can follow the same Position. Call `unsubscribe(id)`
to stop delivery for that ID. To add a Position outside the selected scope,
start a new index with the expanded scope and replay the selected history.

Call `poll(tip, fetch_limit, fetch_block)` with a selected block hash and
height and a function that fetches blocks by hash. The index verifies the
block header and transaction root during replay. Every live Position is
read through the generated layout and checked against its exact Type,
pool and owner Lock. A fetch or validation error preserves the last
successful snapshot and every subscription's delivery state.

`PositionNotificationsV1` reports an initial snapshot and subsequent
changes in subscriber ID order. A present Cell carries its OutPoint, full
output and data bytes, and creation block. A Cell spent without a matching
successor is absent at the new tip. When the common ancestor differs from
the previous tip, all subscribers receive a new observation. A rollback
beyond the retained index history returns `UnknownAncestor` and requires a
fresh replay. Undo and reconciliation use the actual branch point even
after a long forward catch-up prunes old journal entries.

This interface provides best-effort snapshots at polled tips. Several
transitions between polls can result in one observed change. Registration
and delivery state live in the application process. After a restart or an
`UnknownAncestor` response, create a fresh index, register the subscriber
IDs and poll the selected tip for a new initial snapshot. Applications can
reconcile that snapshot against their last delivered state. Subscribers
receive public Cell data and acquire zero transaction or signing authority.
[Two-owner node example](../ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

The [private-node lifecycle fixture](../ckb-sdk-builder/README.md#lp-ownership-and-portfolio-observations)
tracks two wallet Locks and reconciles circulating shares plus the
permanently locked minimum to the actual pool supply.

[`time_observation.rs`](time_observation.rs) decodes the original transaction
input `since` field as a lower bound or a relative delay. It checks that
supplied Header bytes hash to the `HeaderDep` at the requested transaction
index. Header timestamps and wallet deadlines use milliseconds. Encoded
`since` timestamp values use seconds. Chain membership and transaction
maturity are established by the node in its validation context. Wallet
deadlines apply locally. Transaction `since` and `HeaderDep` provide no
chain-enforced upper expiry. [CKB RFC 0017](https://github.com/nervosnetwork/rfcs/blob/master/rfcs/0017-tx-valid-since/0017-tx-valid-since.md)

The [temporal node fixture](../ckb-sdk-builder/README.md#ckb-temporal-admission)
checks all six modes with standard wallet payments. It records both sides
of the pool-admission boundary and checks the actual committed block
against the decoded lower bound. A separate payment uses an unchanged
historical HeaderDep before and after a wallet-only cutoff. An application
that requires an on-chain upper deadline needs an independently agreed
source of current time or freshness.

[`native_capacity.rs`](native_capacity.rs) measures the occupied capacity of
each final Cell from its actual Lock, Type and data bytes. It reports
occupied and available shannons by Lock and computes the network fee as
input capacity less output capacity. Change quotes leave the exact declared
fee and report a sub-minimum remainder as an error. The CKB/token reserve
quote splits capacity into the storage deposit, claim backing, fee
liabilities and trading principal. Swap and liquidity quotes change the
trading principal. Storage changes have their own capacity budget.
[CKB capacity and transaction model](https://docs.nervos.org/docs/tech-explanation/cell)

The [private-node settlement fixture](../ckb-sdk-builder/README.md#native-ckb-and-token-settlement)
funds native/token quotes from two wallets and verifies the four combinations
of amount mode and trade direction on the pinned node. It also follows
storage expansion and contraction under the same provider Lock. The
fixture settles with existing wallet signatures and the ordinary token Type.

The signed mixed-payment fixture executes the existing finance asset Type
and both owner Locks in CKB-VM. Its quote and final bytes agree on native
principal, received tokens, occupied token Cell capacity, wallet change and
the exact fee. Both amount modes and both directions have quote coverage.
The fixture uses a signed provider wallet as its native inventory holder.

[`swap_fees.rs`](swap_fees.rs) prices a fixed fee or a caller-supplied fee
within an explicit bound. Exact-input and exact-output quotes calculate the
minimum gross amount that supplies the rounded net input. The protocol
share rounds down and the LP receives the remaining base fee. Extension
charges enter their separate liability, and extension rebates use that
liability. The upfront gross debit and final wallet debit are both exposed.
The independent BigInt search checks 2,160 amount, fee and rounding vectors.
The concentrated-liquidity fixture feeds only the LP portion into Q64 fee
growth.

Existing constant-product pools use the rational effective input in
[`quote.rs`](quote.rs). For a gross input of 334 at 30 basis points, the
effective input is `3329980 / 10000`, and the reserve receives all 334 units.
The whole-unit fee schedule in `swap_fees.rs` prices a rounded net budget and
leaves one unit of this cap unused. The
[fixed-fee node fixture](../ckb-sdk-builder/README.md#fixed-pool-fee-tiers)
checks the rational calculation and actual wallet and reserve Cells at three
deployed fee tiers.

[`inventory_curve.rs`](inventory_curve.rs) quotes an alternative discrete
linear price curve. After each unit of B is sold, the price of the next unit
rises by a fixed increment. Returning units releases their prices in reverse
order. The supplied pricing reserve A equals the cumulative price of the
units sold. Asset B inventory equals initial inventory less units sold.
The quote applies the same separate fee buckets and reports unused input.
An exact payout must match a discrete price increment, and any gap is
reported with the next attainable amount. Independent unit-by-unit summation
checks 12,096 quotes in both directions and amount modes. This calculator
provides the numeric side of a pricing extension.

[`claim_accounting.rs`](claim_accounting.rs) estimates one-to-one claim
backing by network, custody Script and complete asset identity. It records
deposits, transfers, settlement into the same vault's pool principal and
redemption. Settlement burns the claim and reclassifies its backing as
principal. Redemption burns the claim and releases the same units to the
wallet. The opening and closing quotes keep reserve principal, fees,
refunds and claim backing separate. A caller can combine observed Cell
fragments by holder and claim; duplicate OutPoints are reported. An
independent journal covers two assets and two holders.

[`liquidity_migration.rs`](liquidity_migration.rs) previews a withdrawal,
an optional rebalance on the destination pool and a final deposit. It
preserves the supplied predecessor OutPoints and uses the ordered batch
ledger for all intermediate amounts. The rebalance uses the withdrawal
proceeds. Minimum withdrawal amounts, the swap limit and minimum target
shares apply independently. In the CKB-VM fixture, the existing contracts
execute the three steps as separate signed transactions. Exact final
reserves, LP issuance and wallet refunds agree with the preview.

`quote_funded_migration` prepares the atomic wallet-funded variant. It
reports the amounts that must already be in the wallet for the destination
deposit and any rebalance. The deposit needs two existing wallet asset
Cells covering its offered amounts. A rebalance uses its own wallet input
and an independent pool predecessor. The generated transaction pays all
withdrawal and swap proceeds to the holder, with any unspent deposit
funding returned to the same Lock. The wallet's net token change and
destination shares agree with the logical migration preview.
The [private-node fixture](../ckb-sdk-builder/README.md#prefunded-atomic-liquidity-migration)
executes both shapes through the existing pool and LP policies.

Quotation is based on supplied state. Resolve the actual live predecessors and
complete Script identities before construction, and bind the final signed
transaction to the immutable user intent. The ordinary Type/Lock groups enforce
their own pricing, custody, supply and recipient rules against that transaction.

`recovery.rs` checks actual resolved owner assets, recipients, net debits, fees
and capacity against the immutable intent. A caller can also bind the
creation of a typed non-asset owner Cell with `with_exact_owner_output`.
The intent requires its exact output, capacity and data and checks that
the owner receives it once. `journal.rs` records a durable
operation identity and exact unsigned/signed transaction bytes. Resuming an
operation whose submission began permits observation of the original hash;
it does not create another payment. The [recovery contract](../../docs/CELLSCRIPT_FINANCE_RECOVERY.md)
defines the state machine and its concurrency and reorganisation boundaries.

The runnable public SDK example and exact local-node commands are in
[`../ckb-sdk-builder`](../ckb-sdk-builder/README.md#disposable-financial-node-example).
It pins the node source/binary, resolves genuine deployed CellDeps, constructs
the formal bundle, signs with the upstream SDK, preflights and actually submits
transactions to its disposable node. Its report separates client fault
injection, node observations and confirmation depth.

Focused independent checks from the repository root are:

```bash
cargo test --locked -p cellscript --test finance_math -- --nocapture
cargo test --locked -p cellscript --test finance_quotes -- --nocapture
cargo test --locked -p cellscript --test finance_protocol -- --nocapture
cargo test --locked -p cellscript --test finance_orders -- --nocapture
cargo test --locked -p cellscript --test finance_concentrated_positions --test finance_concentrated_swaps
cargo test --locked -p cellscript --test finance_settlement_batch --test finance_price_history --test finance_route_search
cargo test --locked -p cellscript --test finance_pool_history --test finance_time_observation
cargo test --locked -p cellscript --test finance_native_capacity --test finance_swap_fees --test finance_inventory_curve
cargo test --locked -p cellscript --test finance_claim_accounting --test finance_liquidity_migration
cargo test --locked -p cellscript --test finance_cell_index --test finance_concentrated_pool
cargo test --locked -p cellscript --test finance_time_observation --test typed_runtime_views
cargo test --locked -p cellscript --test finance_protocol migration_quote_matches_existing_signed_withdraw_swap_and_deposit_groups
```

`finance_quotes` uses an independently written Node BigInt model; exact-output
input is also found by monotone integer search. `finance_protocol` and
`finance_orders` execute full transactions with real asset policies and
standard signatures, including hostile builder cases. Generated evidence lives
under `target/finance-protocol-evidence/`. On 2026-11-07 the maintainer cancelled
the mandatory named outside-developer reproduction/report/transaction-evidence
requirement in #55/#60. External reproduction is optional; these internal runs
do not claim it. Independent security review and other requirements remain.
No gates or CI were requested for this work; their acceptance remains pending.
