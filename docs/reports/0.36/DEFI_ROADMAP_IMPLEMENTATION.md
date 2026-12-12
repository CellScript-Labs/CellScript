# CKB-native DeFi roadmap implementation record

This record tracks the work against the published roadmap from compiler
foundations through financial protocols and developer tools. The starting
point is CellScript `0.36` at `1f4652965`. Protocol rules live in ordinary
CellScript packages. Exact on-chain Script groups own custody and state
transitions. Builders supply witnesses and transaction data for those groups
to check. [Published roadmap](https://talk.nervos.org/t/cellscript-roadmap-expanding-the-frontier-of-ckb-native-defi/10936)

Frozen source builds and transaction construction use Developer assurance by
default. This path checks the locked source closure, typed metadata and exact
signed transaction. Architect acceptance adds independent artifact admission and
standalone production verification of the exact deployed ELFs. The paired
finance gates require equivalent signed bytes and node results across profiles.
The maintainer's December 11, 2026 scope update makes executable evidence the
acceptance basis for the roadmap and waives manual review requirements for
this programme. The recorded transaction checks and resource limits still
apply.

## Existing implementation and acceptance evidence

| Roadmap item | Evidence on the starting revision |
| --- | --- |
| #9, ProtocolBundle | Artifact-only multi-Script construction and checking are documented. [ProtocolBundle](../../CELLSCRIPT_PROTOCOL_BUNDLE.md) |
| #28, compatible-open handles | The bounded interface, deployment and runtime policy has admission and mutation coverage. [Open participant contract](../../CELLSCRIPT_OPEN_PARTICIPANTS_PLAN.md) |
| #29, open cross-Script roles | The runtime-selected participant plan identifies the authorizing and verifying Script groups. [Open participant contract](../../CELLSCRIPT_OPEN_PARTICIPANTS_PLAN.md) |
| #47, bounded local collections | Allocation-backed values and bounded collection operations have CKB-VM and machine-checker tests. [Runtime admission](../../CELLSCRIPT_BOUNDED_RUNTIME_ADMISSION.md) · [VM suite](../../../tests/allocated_runtime.rs) |
| #48, nested dynamic ABI | Bounded canonical decoding and generated codecs have dedicated suites. [Nested runtime](../../../tests/bounded_nested.rs) · [Builder codec](../../../tests/nested_builder.rs) |
| #49, heterogeneous selection | Exact roles, correspondence, nested records and business-layout fixtures have VM coverage. [Selection contract](../../CELLSCRIPT_BOUNDED_CELL_SELECTION.md) · [Transaction suite](../../../tests/selection_bundle.rs) |
| #52, custody and LP supply | Actual reserve, asset and LP Scripts execute in pool lifecycle and correctly signed rejection cases. [Finance profile](../../CELLSCRIPT_FINANCE_PROFILE.md) |
| #53, authenticated arithmetic | Checked arithmetic and independently modelled integer rounding execute in VM fixtures. [Math suite](../../../tests/finance_math.rs) |
| #54, constant-product AMM and LP lifecycle | Bounded creation, swaps, deposit and redemption have VM and pinned-node results. [Finance profile](../../CELLSCRIPT_FINANCE_PROFILE.md) |
| #55, independent pool construction | Two admitted profiles have local reproduction evidence. The maintainer made outside reproduction optional. [Branch decision](../../../BRANCHES.md#035--bounded-finance-development) · [Reproduction procedure](../../CELLSCRIPT_FINANCE_REPRODUCTION.md) |
| #56, escrow orders | Partial fills, final fills and cancellation have executable custody and rounding checks. [Order suite](../../../tests/finance_orders.rs) |
| #57, order-to-pool settlement | The case suite binds the pool and order peers and verifies final payments and refunds. [Settlement package](../../../examples/finance/settlement/README.md) |
| #58, allocations and routing | Shared payment allocation and pure two-pool routing have separate local evidence. [Allocation suite](../../../tests/finance_allocations.rs) · [Route package](../../../examples/finance/route/README.md) |
| #59, stale-state recovery and contention | The recovery protocol records local stale-state cases, costs and failed timing observations. [Recovery](../../CELLSCRIPT_FINANCE_RECOVERY.md) · [Resource record](../../CELLSCRIPT_FINANCE_RESOURCES.md) |
| #60, bounded acceptance and reproducibility | The public update records 282 archived transaction replays and 60 committed local-node transactions. The existing finance profile retains independent review and final acceptance dispositions. [Roadmap milestone update](https://talk.nervos.org/t/cellscript-roadmap-expanding-the-frontier-of-ckb-native-defi/10936/6) · [Finance profile](../../CELLSCRIPT_FINANCE_PROFILE.md) |

## Protocol and SDK implementation status

| Issue | Executable evidence and remaining work |
| --- | --- |
| [#61](https://github.com/CellScript-Labs/CellScript/issues/61) | The [pool and client](../../../examples/finance/concentrated-pool/README.md) implement a canonical key, origin-bound permissionless genesis and reserve custody. Version 2 stores two global fee-growth counters. The pinned node fixture checks concurrent idle donations, reconstructs both pools from live blocks and commits independently owned active positions and fee settlements. The wallet-funded swap uses the same pool and reserve custody path. |
| [#62](https://github.com/CellScript-Labs/CellScript/issues/62) | The [math package](../../../examples/finance/concentrated-math/README.md) implements an admitted tick and price domain, range funding and one-step swap calculations. The independent model, generated TypeScript witness codec and native verifier agree on 8,516 VM executions. Pool integration belongs to #61 and #63–#65. |
| [#63](https://github.com/CellScript-Labs/CellScript/issues/63) | The [sparse tick index](../../../examples/finance/concentrated-tick-index/README.md) checks exact single and paired leaf updates and complete forward and reverse nearest-boundary proofs in CKB-VM. The [SDK proof builder](../../../examples/finance_client/concentrated_tick_index.rs) supplies those proofs and both openings for fee settlement. The deployed pool verifies paired changes from the spent root through an intermediate root to its successor. A live swap authenticates the nearest boundary, its changed leaf and the root used for the next step. The [tick history reader](../../../examples/finance_client/concentrated_tick_history.rs) reconstructs the complete nonempty index from confirmed funding and swap transactions. |
| [#64](https://github.com/CellScript-Labs/CellScript/issues/64) | The [position Type](../../../examples/finance/concentrated-position/README.md) binds the pool, origin identity and range. Signed VM transactions settle fees for identical, overlapping and disjoint positions. The pinned node accepts two separate owners at the same range, funding changes, full withdrawal, reopening, transfer and funded closure after the new owner collects the position's fees. Three positions also collect their own post-crossing fees in signed CKB-VM transactions. |
| [#65](https://github.com/CellScript-Labs/CellScript/issues/65) | The [off-chain swap client](../../../examples/finance_client/concentrated_swaps.rs) quotes across pages in both directions and amount modes. It reproduces the independent tick and accepted step vectors, checks user amount limits and reports liquidity, reserve and fee deltas. The [settlement package](../../../examples/finance/concentrated-swap/README.md) executes authenticated bounded swaps in CKB-VM and on the pinned private node. Both node swaps build their proofs from the confirmed tick history. The [single mixed route](#mixed-constant-product-and-concentrated-routes) and [two disjoint paths](#split-paths-through-constant-product-and-concentrated-pools) use the existing prefunded receipt entry. |
| [#66](https://github.com/CellScript-Labs/CellScript/issues/66) | The [client batch ledger](../../../examples/finance_client/settlement_batch.rs) replays ordered constant-product swaps, liquidity changes and donations, scoped by owner, asset and pool. The independent model checks repeated operations and intermediate wallet balances. Existing signed two-pool route fixtures reconcile their actual Cell outputs with the batch quote in both amount modes. Signed concentrated transactions cover a prefunded batch across two pools and two consecutive swaps interleaved with active-range donations against one pool. Signed same-pool transactions also execute a swap followed by a deposit and a withdrawal followed by a swap and redeposit. Two owners can place separate funded orders in one same-pool transcript with one final revision and distinct settlement for each wallet. A [signed delegated payment](#signed-delegated-payment-in-an-ordered-pool) uses actual first-order proceeds to fund the second wallet's order. The [signed forfeiture receipt](#signed-positive-credit-forfeiture) credits only each owner's realised surplus to the same pool's idle reserve allocation. The pinned node compares [mixed Claim and wallet settlement](#mixed-claim-and-wallet-settlement) atomically and sequentially with the same ownership and accounting checks. An [atomic Claim-funded batch](#atomic-claim-funded-concentrated-settlement) settles orders from two vaults across two concentrated pools. The [two-owner extension batches](#ordered-two-owner-concentrated-extension-settlement) close both wallets against one pool and one ordered extension ledger. The [mixed extension batches](#ordered-mixed-claim-and-wallet-extension-settlement) settle an independently funded Claim and wallet in either order. The [four-wallet ledger](#ordered-settlement-for-four-signing-wallets) settles eight signed swaps, payments, donations and forfeitures in one fixed-fee pool update. The [multi-pool wallet ledger](#ordered-wallet-settlement-across-concentrated-pools) shares one signed transcript and reconciles each pool and wallet. The [Claim-backed multi-pool ledger](#claim-backed-credit-in-the-multi-pool-ledger) settles full and partial redemptions in the same signed wallet and pool transaction. The [ordered Position batch](#signed-claim-wallet-and-position-settlement) executes Position funding, Claim redemption and wallet settlement together on the pinned node in matched Developer and Architect runs. [Live opening quotes](#live-multi-pool-ledger-quotes) cover all three multi-pool ledgers and rebind the same command sequence after a tip change. The [pool replacement fixture](#ordered-position-settlement-after-a-live-pool-replacement) rebuilds the Position batch after a signed donation to active Positions. |
| [#67](https://github.com/CellScript-Labs/CellScript/issues/67) | The [claim package](../../../examples/finance/claims/README.md) checks genuine reserves, one-to-one issuance, transfers, splitting, merging and exact redemption under the actual holder Lock. The pinned node committed a direct exchange between two holders, both directions of claim-funded constant-product swaps, and a liquidity deposit funded by two claims. Two authenticated range purchases also debit separate real vaults and pay the original Claim holders in the same signed transaction. The native vault issues, transfers and redeems shannon-denominated claims through the same Type. The [client ledger](../../../examples/finance_client/claim_accounting.rs) reconciles claims, backing and wallet balances. The [signed claim mandate](#scoped-signed-claim-redemption) confirms delegated typed-asset redemption in CKB-VM and on the pinned private node. |
| [#68](https://github.com/CellScript-Labs/CellScript/issues/68) | The [capacity SDK](../../../examples/finance_client/native_capacity.rs) separates tradable principal, occupied storage, claim backing and fees. Pinned-node evidence covers native claim issue and redemption, a [native CKB/token pool](../../../examples/ckb-sdk-builder/README.md#native-ckb-pool-custody), both swap modes and directions, LP entry and partial and full holder withdrawal. [Claim-funded native swaps](#claim-funded-native-pool-swaps) exercise all four direction and amount combinations in signed CKB-VM transactions and commit them on the pinned private node. [Owner-funded storage](#owner-funded-native-pool-storage) grows, contracts and closes an auxiliary pool page with exact refunds. The two [core retirement deployments](#native-pool-retirement) burn their minimum LP and refund deposits on the pinned node, including re-inclusion after rollback and a matched architecture comparison. |
| [#69](https://github.com/CellScript-Labs/CellScript/issues/69) | The [matched check-only swap](../../../examples/finance/hook-policy/README.md) uses two exact children or a separate Type receipt with the same authorization, predicates and settlement. Both routes now have an [origin-bound persistent lifecycle profile](../../../examples/finance/hook-lifecycle/README.md) with distinct selectors for all ten check-only callbacks. The [pinned lifecycle comparison](#pinned-node-check-only-lifecycle) commits both routes in Developer and Architect modes. The separate [inventory result profile](#permissioned-inventory-return-deltas) exercises all four returned-delta permissions. |
| [#70](https://github.com/CellScript-Labs/CellScript/issues/70) | The [fee SDK](../../../examples/finance_client/swap_fees.rs) covers bounded fee quotes, LP and protocol splits, and extension charges and rebates in 2,160 independent BigInt cases. The [fixed-fee node lane](../../../examples/ckb-sdk-builder/README.md#fixed-pool-fee-tiers) settles both directions and amount modes at three live fee tiers. The [governed fee profile](../../../examples/finance/fee-hook/README.md) admits scoped per-swap rates and signed state updates in both hook routes. The [protocol treasury](../../../examples/finance/protocol-fees/README.md) has signed and pinned-node evidence for mixed CKB/token vaults, beneficiary collection and wallet LP operations. The [extension treasury](../../../examples/finance/extension-fees/README.md) settles independent charges and prefunded rebates in signed mixed-pair CKB-VM swaps and on the pinned node under both rate routes. The [offline deployment builder](../../../examples/ckb-sdk-builder/README.md#build-a-governed-fee-deployment) exports both routes in Developer and Architect modes. The [governed concentrated pool](#governed-concentrated-lp-fees) commits an exact fee policy, authenticates signed updates and per-operation rate selection, and settles cross-tick LP accrual. The [concentrated protocol treasury](#concentrated-protocol-fee-custody) separates protocol accrual from LP growth and pays the signing beneficiary out of real reserves. The [matched custody comparison](#matched-concentrated-treasury-custody) covers in-pool and independent reserves under the same signed policy, trades and collections. Both custody models support [reserve-backed protocol fee Claims](#matched-concentrated-protocol-fee-claims). [Concentrated extension settlement](#matched-concentrated-extension-settlement) compares a Type and a child under signed wallet limits and independent backing. The same comparison covers [Claim-funded extension settlement](#claim-funded-concentrated-extension-settlement), including separate rebates and a full Claim redemption. The [signed two-owner batches](#ordered-two-owner-concentrated-extension-settlement) settle extension charges and rebates in one live pool. The [mixed Claim and wallet batches](#ordered-mixed-claim-and-wallet-extension-settlement) apply both funding orders and reconcile independent reserve successors in both deployments. |
| [#71](https://github.com/CellScript-Labs/CellScript/issues/71) | The [linear inventory library](../../../examples/finance/inventory-curve/README.md) quotes both directions and amount modes against independent per-unit summation. Signed VM fixtures and the [pinned private node lane](#pinned-node-inventory-settlement) exercise direct, exact-child and receipt Type settlement against the same reserve, fee and authorization rules. The [owner-funded inventory lifecycle](#owner-funded-inventory-lifecycle) also reconciles stock changes, post-liquidity charges and rebates, donations and both extension asset withdrawals. The [version 2 inventory profile](#permissioned-inventory-return-deltas) settles separately granted before-swap, after-swap, post-add and post-remove results. The [version 3 inventory profile](#shared-inventory-lp-acceptance) adds independent LP issuance, transfer and redemption. The [deferred rebate profile](#funded-deferred-inventory-rebates) reserves a separately authorised bought-asset rebate and supports later redemption or mutual cancellation. The [governed return profile](#governed-inventory-return-permissions) supports revocation and restoration of return permissions within a deployment-pinned ceiling. |
| [#72](https://github.com/CellScript-Labs/CellScript/issues/72) | The [time observation client](../../../examples/finance_client/time_observation.rs) decodes the six input `since` domains, binds supplied Header bytes to the transaction dependency index and applies a local wallet cutoff. The [private-node fixture](../../../examples/ckb-sdk-builder/README.md#ckb-temporal-admission) shows immature and mature admission for all six domains and includes an unchanged historical HeaderDep after a wallet-only deadline. The existing typed runtime-view tests exercise the CKB-VM readers. The [wallet cutoff fixture](#wallet-deadlines-for-orders-and-signed-intents) applies the client policy to an escrow order and both signed swap intent modes. An upper chain expiry requires an additional agreed source of freshness. |
| [#73](https://github.com/CellScript-Labs/CellScript/issues/73) | The [client history](../../../examples/finance_client/price_history.rs) computes time-weighted price, tick and active liquidity. The independent model checks 820 irregular windows. The node adapters reconstruct [constant-product](../../../examples/finance_client/pool_history.rs) and [concentrated](../../../examples/finance_client/concentrated_history.rs) state through rollback and reinclusion. The [wallet consumer](../../../examples/finance_client/price_consumer.rs) binds a constant-product window to the exact pool, asset direction and live predecessor, then applies a price floor to a signed node transaction. The concentrated node lane integrates six intervals with active liquidity from confirmed states and checks the stale-window response. The [concentrated wallet consumer](#historical-price-limits-in-concentrated-wallet-swaps) writes directional price limits into signed swap receipts in both amount modes. The [persistent price reader](#persistent-price-history-for-long-lived-pools) resumes authenticated observations across restart, rollback and reinclusion for both pool models. The [on-chain observation page](#on-chain-concentrated-price-observation-pages) maintains a bounded pool-linked cumulative history. Both publication architectures feed the [external price-gated escrow](#external-price-gated-escrow), which pays a beneficiary from an authenticated window or returns funding through an absolute-block refund. |
| [#74](https://github.com/CellScript-Labs/CellScript/issues/74) | The [LP portfolio client](../../../examples/finance_client/share_portfolio.rs) observes exact-owner constant-product LP holdings and emits read-only deltas across node tips. The [private-node fixture](../../../examples/ckb-sdk-builder/README.md#lp-ownership-and-portfolio-observations) confirms partial transfer, rollback and reinclusion, increase, merge, partial redemption and holder exit. The [range fixture](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture) also executes ownership change and refunds capacity to the new owner after principal and fee settlement. The [read-only Position watcher](../../../examples/finance_client/concentrated_position_watch.rs) follows the exact Type and verifies the indexed owner and pool. The signed CKB-VM lifecycle is replayed as blocks to observe transfer, closure, rollback and re-inclusion. The [live fee quote](#live-concentrated-position-fee-quotes) follows the current Position and reserve Cells into the collection builder. The [fee-collection mandate](#delegated-position-fee-collection) exercises one delegated Position operation. [Shared subscriptions](#non-custodial-position-subscriptions) give multiple local subscribers versioned snapshots with branch continuity. The subscription profile uses best-effort off-chain delivery. Independent integrator evidence remains open. |
| [#75](https://github.com/CellScript-Labs/CellScript/issues/75) | The [migration client](../../../examples/finance_client/liquidity_migration.rs) plans a withdrawal, optional rebalance and redeposit with exact intermediate balances. The [private-node fixture](../../../examples/ckb-sdk-builder/README.md#prefunded-atomic-liquidity-migration) executes prefunded migrations across two and three distinct pools. The [fixed-fee same-pool plan](#signed-same-pool-liquidity-migration) reuses withdrawal proceeds with one pool successor and authenticates either a selected swap or a skip. The [destination-pool plan](#signed-migration-with-a-destination-pool-rebalance) performs all three steps with one successor per pool and no token prefunding. The [authorized policy lane](#authorized-migration-between-deployed-pool-policies) settles fixed-fee share migration between distinct export and import ELFs. The [concentrated Position command and permit](#concentrated-position-migration-command-and-permit) quote both live ranges and pass paired CKB-VM admission tests. The [atomic skip branch](#signed-atomic-concentrated-migration-without-a-swap) settles both funding transitions in signed CKB-VM transactions and on the pinned CKB node in both assurance modes. The [selected swap](#selected-destination-swap-in-a-concentrated-position-migration) also settles on the pinned node under both receipt architectures and both assurance modes. The [atomic Claim swap plan](#atomic-exact-output-claim-swaps) compares two exact-output trades and their refunds against sequential settlement. The [native Claim and wallet plan](#mixed-native-claim-and-wallet-command-plan) pairs native and typed payouts under separate owner limits. The [closing and sweep variant](#native-claim-close-and-wallet-sweeps) fully closes the Claim and consolidates the two owners' existing wallet fragments with the trades. The [live replacement comparison](#native-sweep-recovery-after-a-competing-trade) rebuilds that plan under the original authorization after a competing trade. The [live multi-pool ledger](#live-multi-pool-ledger-quotes) binds ordered wallet, Claim and Position commands before signing and refreshes expired quotes. [Atomic initialization and first provision](#atomic-pool-initialization-and-first-provision) matches the sequential fixed-fee path under one deployment. Other command families remain open. |
| [#76](https://github.com/CellScript-Labs/CellScript/issues/76) | The [A-for-B mandate](#signed-intent-acceptance-on-the-pinned-ckb-node), [typed-asset Claim mandate](#scoped-signed-claim-redemption), [native CKB Claim mandate](#native-ckb-claim-authorization) and [Position fee-collection mandate](#delegated-position-fee-collection) bind owner-registered and detached authorization to an exact genesis HeaderDep. The [two-mandate batch](#atomic-two-mandate-swap-batch) combines two pool-disjoint swaps with independent nonce and revocation state. |
| [#77](https://github.com/CellScript-Labs/CellScript/issues/77) | The [route search client](../../../examples/finance_client/route_search.rs) quotes bounded simple paths and pool-disjoint splits and ranks by net amounts and fee estimates. The [Cell index](../../../examples/finance_client/cell_index.rs), [RPC bridge](../../../examples/finance_client/cell_index_rpc.rs) and [automatic recovery](#automatic-cell-index-recovery) support bounded rollback across process restarts. [Multi-pool materialization](#constant-product-multi-pool-route-materialization) builds a single route or a split through existing constant-product pool deployments. The pinned-node fixture covers a same-tip stale rebuild, single-route execution and signed comparisons with two two-hop branches. Confirmed block replay and verified disk checkpoints feed the concentrated quotes. The [mixed-model fixture](#mixed-constant-product-and-concentrated-routes) settles one prefunded route in both directions and amount modes. The [mixed split fixture](#split-paths-through-constant-product-and-concentrated-pools) settles two disjoint paths and compares their quotes against the best single path at the same tip. [Authenticated inventory quotes](#extension-aware-inventory-quotes) support direct, child and Type receipt settlement for the original, return-delta and shared-LP profiles. [Automatic tick checkpoint recovery](#automatic-tick-checkpoint-recovery) selects and reauthenticates cached state before quoting. The [governed fee claim query](#live-governed-fee-claims) feeds protocol collections and extension adjustments from live custody. The [live concentrated Position fee query](#live-concentrated-position-fee-quotes) feeds partial and final owner collections and signed mandate collection. The [governed fee reader](#live-concentrated-fee-policy-quotes) prices from the current policy Cell and joins the authenticated tick state at the same tip. [Bounded discovery for governed swaps](#governed-quotes-in-bounded-route-discovery) carries the exact order and dependencies through signing for all three custody profiles. [Live extension charge and rebate routes](#live-concentrated-extension-routes) cover the single-swap wallet and Claim receipts under both extension architectures. [Live ordered extension quotes](#live-ordered-extension-batch-quotes) also cover both wallet and mixed wallet-Claim pairs. [Live multi-pool ledger quotes](#live-multi-pool-ledger-quotes) cover wallet, Claim and Position openings and re-quote the original transcript when the tip advances. [Key-based pool discovery](#key-based-concentrated-pool-discovery) recovers pool origins and live reserves from admitted keys for the signed Position lanes. Other extension policies still need their own quote coverage. |
| [#78](https://github.com/CellScript-Labs/CellScript/issues/78) | The [same-manager route hook](#same-manager-hook-across-two-pools) composes a public check-only extension with two separately held pools. Exact-child and Type receipt delivery have matched signed-node evidence. Independent human review of the broader extension corpus remains open. |
| [#79](https://github.com/CellScript-Labs/CellScript/issues/79) | The [stateful solvency checker](#stateful-differential-solvency) reconciles physical reserves, Position liquidity, Claim backing and occupied CKB at each signed checkpoint. The [native Claim campaign](#generated-native-claim-campaign) shrinks a failing signed history. The [concentrated range campaign](#pinned-node-concentrated-liquidity-replay) compares split and unified receipts. The [mixed extension campaign](#generated-mixed-extension-campaign) compares exact child and receipt Type delivery. The [two-hop route campaign](#generated-two-hop-route-campaign) checks exhaustive splits. The [Position migration campaign](#generated-position-migration-campaign) checks repeated-pool commands, stale rebuilds and owner fee collection. The [protocol treasury replay](#protocol-fee-custody-and-claim-solvency) compares physical fee backing and all Claim liabilities at each signed checkpoint under both custody models. |

### Concentrated tick proofs and route inputs

The Rust SDK reconstructs the committed tick root from the complete initialized
set and the full pool Type hash. It derives ordered quote inputs and each
directional path from the same index. The independent full-tree model compared
39 SDK-generated boundary proofs byte-for-byte. The same proofs passed as
witnesses through the existing CellScript verifier in CKB-VM. The suite covers
a complete 8,193-tick index, sparse pages and empty roots. Route tests classify
a stale root or a different pool as incomplete tick state for single-path and
split discovery. The mixed exact-output route retains the same predecessor
coordinate and quote for its verified tick set.

The range updater authenticates a lower leaf update from the predecessor
to an intermediate root, then an upper leaf update from that root to the
successor. It checks opposite signed net deltas, gross amounts, active
liquidity for the half-open range and the outside growth of existing,
initialized and cleared leaves. The Rust SDK adjusts the single changed
sibling in the upper proof. A complete tree independently recomputes ten
SDK-produced proof and result tuples, including adjacent boundaries and a
tree with all 8,193 admitted ticks already initialized.

The initial independently checked range ELF was 32,672 bytes. It executed 25 model
cases at a maximum known successful cost of 463,769 cycles. The largest
encoded witness was 1,425 bytes. Authentic roots with altered net or growth
values and a stale upper path were rejected. This exercises existing
package linking, fixed witness records and short-circuit Boolean blocks.
The production build from the frozen package left its lockfile byte for
byte intact. The CLI and the generated TypeScript SDK produced the same
1,425-byte fixed witness. The generated SDK rejected a path shortened by
one byte. The ELF hash was
`d9bd891c39ee1ad17dbc97c83f00672841ac939857f5d0260ba66a3f1e610430`.

The version 2 pool stores both global fee-growth fields. Its position
transition still needs to bind those counters, the tick roots, the position
and its reserve movements in the same transaction.

### Concentrated position principal and fees

The position accounting library composes both tick proofs with the existing
price and funding formulas. It checks accrual at the old liquidity,
fractional carry, close and reopen checkpoints, and the exact amount paid.
Zero-delta realisation authenticates two openings against the same root and
rejects a second payment after a full collection.

The CKB-VM fixture executed 27 new cases across funding, fee realisation
and funding from actual input and output Cell data. The Cell-data entry
rejects changed pool roots, identity, spacing, principal, fee inventory
and position liquidity with the original witness. Its ELF is 89,296 bytes,
its witness payload is 1,445 bytes and the highest measured successful
cost is 588,763 cycles. This exceeds the idle pool's existing 64 KiB
fixture budget. The integrated profile needs a fresh size measurement,
including opportunities to share repeated field reads, before fixing a
production limit. The fixture uses existing grammar, typed Cell data
views, bounded witness structs and frozen package dependencies.
All three production builds preserved the four-node lockfile and passed
independent source and artifact verification. The native CLI and generated
TypeScript encoder produced the same 1,445-byte Cell-data witness. The
Cell-data ELF hash was
`0a3e13262789478dd66b742116eb576da9e9d32ef1e9b6c2226348eba0a6d8a3`.

### Live concentrated Position fee quotes

The SDK quotes from one confirmed block by joining the exact Position
Type, the live pool state and both sibling reserves with the authenticated
sparse tick index. The generated Position layout supplies the owner
commitment, range, liquidity, accrued fees and Q64 carry. The query checks
the Reserve Lock arguments, ordered asset Types, exact custody amounts
and creation coordinates. It verifies liveness of all four predecessors
at the same tip before returning the quote.

At positive liquidity, the query opens both funded boundaries against the
pool's tick root and computes accrued growth using the existing modular
arithmetic. At zero liquidity, it keeps the stored checkpoint, owed fees
and fractional carry, including when the authenticated proof shows that
both boundaries are absent. The quote supports full, partial and one-sided
collection and zero-payout accrual. A payout reduces only the Position's
liability and the matching pool fee inventory. Principal and other
liabilities retain their existing settlement rules.

The direct collection builder uses the quoted predecessors, pool balances,
generated Position data and canonical tick proof. It checks the current
owner and liveness before signing and compares the confirmed successor with
a new quote. The warm quote recovers from both the Cell and tick
checkpoints. The fixture keeps a separate cache directory from the
wallet-swap cold-start measurement so each acceptance case exercises its
intended recovery path. The signed mandate uses the same quote with the
exact custody Lock and reconstructs the collection after a donation spends
the quoted pool state. The original owner authorization is used for the
rebuilt detached collection.

Both receipt architectures produce the same fee entitlements, payouts,
remaining liabilities and fractional carry. The second owner collects
`[50, 0]` from `[125, 250]`, then collects the remaining `[75, 250]` from
the confirmed successor. The first owner collects `[250, 500]` on the
same range. After transfer and the final funding withdrawal, the recipient
collects `[125, 250]` at zero liquidity. Each signing path uses its admitted
fee witness and on-chain authorization.

| Collection | Two receipt Types (cycles) | One receipt Type (cycles) | Two receipt Types (bytes) | One receipt Type (bytes) |
| --- | ---: | ---: | ---: | ---: |
| Partial payout | 2,416,195 | 2,425,330 | 4,125 | 4,088 |
| Remaining payout | 2,454,264 | 2,439,486 | 4,226 | 4,189 |
| Same-range first owner | 2,445,354 | 2,435,059 | 4,226 | 4,189 |
| Retired recipient | 2,400,248 | 2,380,500 | 4,226 | 4,189 |

All direct collections use 1,267 witness bytes. Within each architecture,
the Developer and Architect runs produce byte-identical ELFs and signed
transactions and agree on fees and cycles. The paired check replays six
Developer transactions per architecture, including the two swaps that
exercise tick recovery, and independently verifies all 13 Architect ELFs.
The signed mandate pair replays 18 Developer ProtocolBundles and verifies
eight Architect CellScript ELFs, including the six deployed CellScript
programs. Its pinned external BIP340 verifier is checked by deployment
hash. Both mandate runs agree on signed bytes, 18 commits, nine verifier
rejections and one stale-input rejection.

| CKB 0.207.0 lane | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Two receipt Types | `6e9b8de35105feaf3822c7fc2ac49292f034e9f467a7e61cabf7ea34de8b05f1` | `4c7a8cfe5efb7e8bff3ead55bb0003ebb2603c502e2cafe3c7c6735a353f95ef` |
| One receipt Type | `389a97cc3b73a5f3d45727ea70fdcbb4e3d793a5a494353a4524e3ab3812b9ab` | `edb0e2f41fb12083e4e2699498959c912341f7eea2a9e1729a0934f86bc7670d` |
| Signed Position mandate | `d3602e7c11de32885f5aa4f6833ecd11a0c8cfaa1a77668a652b04398c290068` | `0f4c28fb1ae024605dffc6a615c77f178188cd511d4650e285197b065ff5ef01` |

Both receipt architectures use the same SDK and compiler path. The live
query required no new compiler, grammar, ABI or package resolver changes.
[Position fee SDK](../../../examples/finance_client/concentrated_position_fees.rs) · [Paired node commands](../../../examples/ckb-sdk-builder/README.md#comparing-the-range-receipt-types)

### Non-custodial Position subscriptions

The shared SDK index follows an admitted set of up to 64 Position Types for
up to 64 subscribers. It delivers an initial state and later changes at polled
tips, ordered by local subscriber ID. It reads the generated Position layout
and checks the exact Type, pool and owner Lock. Unsubscribing removes the
local registration. The SDK returns public Cell bytes and chain coordinates.
Funding and collection execute the Position and pool Scripts. Standalone
transfer and closure execute the Position and owner Lock groups.

The comparison polls one index per Position and a shared index at the same
tip. Both paths read the same block bytes and match previous and current Cell
records, including OutPoints and creation blocks. Sharing the index eliminates
duplicate block fetches and replay for a group of subscribers. Observer
isolation remains a reason to use a separate index when one subscriber needs
its own chain selection or polling cadence.

The shared index retains the common ancestor from replay. Before this change,
the final rollback journal could report only whether it still retained the
previous tip. A long forward catch-up can prune that tip. Capturing the
ancestor before replay resolves the ambiguity without extending rollback
history or changing the generated layouts. Failed fetches and invalid
Position data leave the previous successful snapshot available for retry.
This round changes SDK indexing. It exposed no additional compiler, grammar,
ABI or package resolver work.

The signed CKB-VM lifecycle exercises issuance, ownership transfer, fee
settlement, closure, rollback and re-inclusion. It checks fetch failure,
retry, invalid pool bindings and local unsubscribe. The ten Cell index
tests also pass.

The pinned CKB 0.207.0 comparison uses CKB SDK Rust v5.1.0. Both index designs
track the same two independently owned Positions. Each observed partial
collection, final collection and closure matches the expected live OutPoint.
Five polls emit updates for both subscribers, then the second subscriber,
then both, then the first, and finally neither after unsubscribe.

| Range receipt fixture | Independent watcher block fetches | Shared index block fetches | Node report SHA-256 |
| --- | ---: | ---: | --- |
| Two receipt Types, Developer | 1,058 | 529 | `e636d1f778def4d600a01161029e69dafb310c4537f9c6dacdcb7e8378301a90` |
| One receipt Type, Architect | 1,018 | 509 | `656e34f58296bb5f607617efa20e72f6ded7e3308633d01b36e6f79423081d75` |

The comparison is within each run. The two deployments start with different
block heights. Both retain the same compiler snapshot throughout their run.
The later [recovery qualification](#time-price-history-and-position-recovery)
also rolls back a committed closure and re-includes its signed bytes.

[Subscription interface](../../../examples/finance_client/README.md#subscribe-to-concentrated-positions) · [Node fixture](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Global fee growth in the pool Type

The version 2 pool state occupies 504 bytes and has a 200-byte key prefix.
The two 16-byte growth counters sit before idle surplus and revision. The
504-byte record fits the compiler's current 512-byte fixed-view ceiling
with eight bytes available. Existing typed input and output views and the
fixed Cell codec encode and read the counters.

The actual pool Type checks active donations against the two continuing
reserve Cells. A donation adds to position-fee inventory and adds
`floor(deposit * 2^64 / active_liquidity)` to that asset's growth. Idle
donations use the surplus balances. Both branches preserve the immutable
configuration, root, price, liquidity, principal and other liabilities.
The active fixture starts from an explicitly seeded active predecessor
with a range root produced by the SDK. It executes two signed successor
transactions with every participating Script group at 2,003,138 and
1,992,277 cycles. Each transaction is 2,670 bytes with 193 witness bytes.
The pool ELF is 60,696 bytes, within the existing 64 KiB fixture budget.
Fresh CKB-VM archive replay reproduced all eight signed fixture cases
including the initial asset issuances and the four negative donations.

The pinned version 2 private-node run committed eleven cases at CKB
revision `f7fa4436737756f97a24e254f22c13a36316ecea`. Both idle donations
entered block 118. The fixture rolled back to height 115 and re-included
the signed donations at height 119. The named layout and the compact
discovery reader both reported zero fee growth in each asset. The
occupied capacity was 64,200,000,000 shannons per pool state. The report
SHA-256 is
`44db33c401a737fa9ae6ceeb20e1c2cb88d5125ee9d557f1d7d054d221e70a7e`.

### First funded range in the pool Type

The first-position path opens from an empty tick root and encodes the
owner Lock and both bounds in the position identity. Its exact Type code
hash joins the application deployment digest. The pool computes the
initial root from both funded leaves and checks rounded-up principal in
both continuing reserves. The position Type requires the same bound
predecessor and an empty-to-nonempty root change in the transaction.
The pool and position use existing typed Cell data and generated witness
codecs.

On the pinned private node, opening [4,036, 4,156) with 7,000 liquidity
deposited 42 units of each asset. A subsequent transaction donated 61 A
and 31 B to the same active position range. Newly committed pool and
reserve Cells matched the SDK output bytes. The position record was
observed after the donation. The opening consumed 2,275,016 cycles, with
3,166 transaction bytes and 237 witness bytes. The donation consumed
1,980,250 cycles, with 2,744 transaction bytes and 193 witness bytes.
The pool ELF is 87,816 bytes. The archived idle-only fixture used a
64 KiB ceiling. This candidate adds an 88 KiB fixture ceiling for the
combined path. The 13-case node report SHA-256 is
`39fb692d868685da899f8d52f9f9db125be1d07c01c28ac9e3e18b2ca0b3134f`.
Fresh VM replay covered all 14 cases in the opening archive, with the
Position Type among the checked script groups.

The preceding backend run passed the stateful CKB lane and then stopped
at the counter-node test because the gate did not pass the pinned
checkout to that test. The backend wrapper gives both stages the same
explicit or sibling checkout. The counter still checks the receipt,
binary and source identities independently.
The candidate business corpus was recalculated for the gate script edit
over the same 94 evidence files.

On the archived original pinned CKB node run, both idle donation successors entered block 114 at
pool revision 1. The SDK decoded the confirmed Cells with the generated
`PoolState` layout. Both committed roots were zero and both states held zero
active liquidity at tick index 4,096. The fixture produced four 448-byte
exhaustion paths and eight off-chain quotes, each with the explicit
`NoActiveLiquidity` result. The two pools held idle reserves of [50, 20] and
[51, 20]. The nine-case run's `finance-node-report.json` had SHA-256
`4117287c7d2ecdeb37d37d3ce7b85cb7e0070809488f8e039c25e6b96079ae0d`.

### Atomic pool initialization and first provision

The optional fixed-fee pool and Position actions support both atomic
funded creation and ordinary sequential creation and provision. The atomic
transaction consumes a wallet capacity Cell and two asset Cells. It creates
the pool, two reserves, the first Position, two asset refunds and a capacity
refund. The pool and Position identities bind the real consumed outpoint.
The same wallet Lock authorizes all debits and controls the Position and
refunds. The pool verifies the initial tick root and the exact grid price.
The Position independently checks its owner, origin and rounded principal.
Both paths start with empty fee inventories and zero fee growth.

The SDK reuses the first-range quote for both paths, including the caller's
contribution bounds. Cold replay accepts a funded anchor after validating
the confirmed transaction, recomputing its pool and Position identities,
and rebuilding its authenticated tick leaves. The archive checker derives
both roots and the exact principal again from the signed Cells and checks
asset and capacity conservation.

On pinned CKB revision `f7fa4436737756f97a24e254f22c13a36316ecea`,
both paths funded 7,000 liquidity in [4,036, 4,156) from 500,000 units
of each asset. Both deposited 42 units per asset, below the 100-unit
contribution bound, and refunded 499,958 units per asset to the same
wallet Lock. Cold replay at the same tip recovered matching tick leaves.
The pool identities and root domains differed because each creation used
its own real funding outpoint. The atomic state had revision 0 and the
sequential funded successor had revision 1.

| Node transaction | Cycles | Transaction bytes | Witness bytes | Fee (shannons) |
| --- | ---: | ---: | ---: | ---: |
| Atomic funded creation | 2,214,199 | 3,108 | 237 | 100,000,000 |
| Sequential empty creation | 1,846,059 | 2,686 | 193 | 100,000,000 |
| Sequential first provision | 2,378,204 | 3,240 | 237 | 100,000,000 |
| Sequential total | 4,224,263 | 5,926 | 430 | 200,000,000 |

The two assurance modes committed eight cases each with identical
deployment hashes and measured results. The solvency checker matched the
signed cases, replayed four frozen-source bundles and independently
verified all seven deployment ELFs. The replay report SHA-256 is
`7a5a8a023ba0bb7a8aa5208594fe3fe7240b11144a49edb1a51e24a6362fd266`.
The funded pool and Position ELFs measured 141,728 and 108,200 bytes,
respectively. The signed CKB-VM
test rejected a changed origin, owner, grid price, tick root, revision,
asset refund owner and rounded principal. The ordinary signed regression
also passed first funding, donations, fee collection and liquidity changes.

A compile probe placed the funded and ordinary paths behind a Boolean
helper argument. The ordinary ELF measured 134,304 bytes with that
arrangement and 128,400 bytes with entry-level selection and shared output
admission, against its existing 128 KiB budget. The funded profile uses its
own 140 KiB fixture ceiling.

A narrower probe isolated the compiler defect on the frozen shared-transition
source. The ordinary entry already proved the funded branch unreachable,
but its previously collected callable closure still emitted
`initial_funding` without any call sites. Rebuilding the closure after
specialization reduced that ELF from 131,488 to 129,600 bytes with the same
source and deployment bindings. The independent checker accepted both
builds. The new lowering record dropped one helper and preserved the exact
resolved effects of all 33 retained callables. A general compiler regression
checks both settings of a literal helper argument and runs their surviving
capacity checks in CKB-VM. Source validation still runs before specialization.

Both source arrangements now fit the ordinary budget under the same bound
dependencies. Their funded rebuilds reproduce the exact pool ELFs from the
paired node archives. Both archives check the same grid price, origin,
Position, reserve and refund requirements. They settle 42 units per asset
and recover the same normalized tick leaves. The existing layout uses a
smaller ordinary ELF and the shared transition uses a smaller funded ELF.
The published package retains its entry-level selection.

| Pool check layout | Ordinary ELF bytes | Funded ELF bytes | Atomic cycles | Sequential total cycles |
| --- | ---: | ---: | ---: | ---: |
| Entry-level selection | 128,400 | 141,728 | 2,214,199 | 4,224,263 |
| Shared transition with constant mode | 129,600 | 138,408 | 2,195,795 | 4,193,691 |

The paired solvency report for the shared transition has SHA-256
`8c4d303a967955a2df9d601d62bdc074542da022a3edcbc3fa4723fbdb379136`.
With cache generation v356, fresh pinned-node runs of the published layout
reproduced all seven deployment ELFs, eight signed transactions and their
cycle counts in both assurance modes. The paired solvency checker replayed
four frozen-source bundles and independently admitted all seven ELFs. The
new report SHA-256 is
`313cb73e9ac1a0d66540678bbb0df2dbe466e19c007abd768121b76ead41b9cb`.

[Transaction layout and Script requirements](../../../examples/finance/concentrated-pool/README.md#funded-genesis)
[Pinned-node comparison](../../../examples/ckb-sdk-builder/README.md#concentrated-funded-genesis)

### Settlement of a live concentrated position

The pool Type and Position Type settle fees against the same spent position
and predecessor pool. Both boundary openings stream from the 1,026-byte
`WitnessArgs.output_type` field. The transaction can record accrued fees
without a payout or collect them directly to the recorded owner Lock. The
tested pool keeps the same root, liquidity, principal and growth counters
through settlement. The inventory and reserve amounts decrease by the
actual payment, while fractional Q64 balances carry forward.

The signed CKB-VM lane opened 7,000 units of liquidity, donated 61 A and
38 B across two donations, realised the fees and paid 60 A and 37 B.
The remaining reserve liability was one unit per asset. Realisation cost
2,329,178 cycles with 3,647 transaction bytes and 1,235 witness bytes.
Collection cost 2,333,704 cycles with 4,115 transaction bytes and 1,267
witness bytes. A wrong Merkle sibling, truncated proof, forged fee balance,
redirected payout and stale checkpoint were each rejected.
Fresh archive replay reproduced all 21 signed VM cases.

The pinned CKB node run committed 14 cases. Its combined realisation and
collection paid [60, 30] from the [61, 31] donation, preserving [1, 1] in
fee inventory and both fractional carries. The SDK built and signed the
transaction using the checked ProtocolBundle. Dry run and transaction pool
admission both reported 2,364,681 cycles, and the node committed the
4,152-byte transaction with 1,267 witness bytes in block 174. The report
SHA-256 is
`de67f4ba38556edee98f403c0b1c3bef2d0084382601f4763b7542991654e5d5`.

The exact test ELF grew from 87,816 to 130,280 bytes. An array-materialising
variant produced a 131,872-byte ELF. Streaming the 14 sibling reads along
each path reduced the result by 1,592 bytes and removed the local fixed-array
construction. The focused fixture uses a 128 KiB ceiling for the current
pool ELF. The existing non-settlement transaction bounds still apply.

### Liquidity changes in the live pool

The existing position spends together with the pool and both reserves.
The pool verifies two tick leaf updates with a shared intermediate root
and checks active liquidity and reserve custody. The exact Position Type
verifies the principal and fee equations and the recipient against the
same pool input, successor, position coordinates and witness. The
1,188-byte proof carries both predecessor and successor leaves and their
paths. Its encoder matches the independent full-tree model byte for byte.
The pool preserves fee inventory during changes to principal.

The pinned CKB node committed all 18 fixture cases. These four operations
followed the confirmed opening, donation and fee collection. Every
resulting pool, position and reserve Cell matched the SDK bytes.

| Operation | Resulting liquidity | Principal A and B | Node cycles | Transaction bytes | Witness bytes |
| --- | ---: | --- | ---: | ---: | ---: |
| Increase | 9,000 | 12 each deposited | 2,692,987 | 4,402 | 1,429 |
| Partial decrease | 6,000 | 17 each returned | 2,688,629 | 4,314 | 1,429 |
| Full liquidity withdrawal | 0 | 35 each returned | 2,558,349 | 4,314 | 1,429 |
| Reopen the same position | 4,000 | 24 each deposited | 2,533,689 | 4,402 | 1,429 |

Full withdrawal cleared both initialized boundaries and the resulting
root was zero. Rounding left two units of each asset in principal
inventory. The position retained its owner, Type identity and fractional
fee carry. Reopening checkpointed the new liquidity at zero inside
growth with the previous nonzero global growth still recorded.
The node report SHA-256 is
`3ee3cc22087fdbc5ce138f12870f406cfcffa2e94551f55ac0b5782ed810bf4d`.

Placing all update checks in the pool produced a 4,612,310-byte lowering
record. The checked module projection rejected that record with V2400
under its 4 MiB file limit. The pool and Position Type now carry
3,728,050 and 2,060,591 bytes respectively under the same limit. Their
ELFs are 130,056 and 93,792 bytes. The standalone paired-update
fixture uses a 33 KiB ELF ceiling after sharing its range validation
with the streaming witness path. The single-update and nearest-boundary
ceilings still apply.

Fresh CKB-VM replay reproduced all 31 signed cases in the funding archive.
Negative cases include a substituted intermediate root, a changed upper
path, a forged liquidity delta, a changed fractional carry, a redirected
refund and reclassification between principal and fee inventory.

### Independently owned concentrated positions

Additional openings spend the live pool and both reserves. The pool
authenticates the two updated boundary paths and the new active liquidity.
The Position Type validates the signing owner's input, the origin-derived
identity, the rounded principal and the inside checkpoint. The spent pool
OutPoint distinguishes successive openings with the same owner and range.
The first opening still uses its compact witness.

The signed VM fixture uses two owners and four positions. Alice funded
4,096 units in [4,036, 4,156) before the first donation of [64, 40].
Bob then funded 1,024 units in that same range. Alice added 2,048 inactive
units in [3,976, 4,036), sharing a boundary with the existing range.
Bob added 3,072 overlapping units in [4,096, 4,216). The second donation
of [80, 48] was divided among 8,192 active units. The independent expected
payments were [104, 64] to the first position, [10, 6] to the identical
range, [30, 18] to the overlapping range and [0, 0] to the inactive range.
The three positive collections exhausted fee inventory and preserved
the reserve principal and root.

An inactive position opening against an older shared tick reproduced a
negative inside checkpoint. The position stores signed inside values
modulo `2^128` using its existing Q64 fields. Tick-outside values remain
bounded by the checked global fee counter. With both boundaries live,
crossing preserves the signed inside value and subsequent active growth
can increase it by at most the increase in global growth. Modular
subtraction therefore recovers the same increment in the retained
checkpoint domain. Accrual rejects an increment above global growth.
Independent BigInt vectors and a checked synthetic VM crossing exercised
the transition from a negative checkpoint through zero.

Full-transaction rejections cover backdated checkpoints, substituting the
named owner, a payout to an inactive position and a second collection
against remaining inventory belonging to the other positions. Fresh CKB-VM
replay reproduced all 19 signed cases.

The pinned node committed 24 cases. It opened the second owner at the
same range after [125, 250] had already been donated, then donated
[250, 500] with both owners active at equal liquidity. The original owner
received [250, 500] and the second received [125, 250]. The second opening
used 2,698,718 cycles, 4,358 transaction bytes and 1,429 witness bytes.
The two collections used 2,415,729 and 2,415,498 cycles, each with 4,152
transaction bytes and 1,267 witness bytes. The two remaining units of
fee inventory were the earlier one-per-asset rounding residue.
The node report SHA-256 is
`11b5ab18f4004c9ef0ccf0f7223ee1570fb0de810ad0ae73c6e2dcd6d75ba66b`.

The pool and Position ELFs are 120,864 and 97,960 bytes. Their lowering
records are 3,611,240 and 2,182,008 bytes under the existing 4 MiB
projection ceiling.

### Transfer and closure of concentrated positions

A transfer spends the live Position Cell under its current Lock. It
continues the full original Type and changes the owner and Lock together.
The pool identity, range, principal entitlement, fee checkpoints,
outstanding fees, fractional carry and attached capacity are preserved.
Closure spends a position with zero liquidity and zero whole fees owed
and returns its complete CKB capacity to the current Lock. The refund is
an untyped Cell with empty data at the position input's global index.
Retiring sub-unit carry leaves the corresponding reserve inventory in
the pool. Both operations use the position and a separate fee input.

The signed VM lineage opens a 4,000-unit position and makes a [126, 251]
donation. The new owner withdraws all principal, retires both initialized
ticks and collects [125, 250] from the zero-liquidity position before
closing. The SDK's fee-account reader now preserves the existing
checkpoint on collection from a retired position. Reopening derives the
checkpoint from the new roots. Rejections cover closing a
funded position, closing with fees unpaid, resetting accrued fees or the
range during transfer, binding the wrong Cell, redirecting the payout
to the former owner and short or misplaced capacity refunds. Fresh
archive replay reproduced all 21 signed cases.

The pinned private node committed 29 cases. After transfer the recipient
withdrew [23, 23] of principal, collected [125, 250] and received
100,000,000,000 shannons in a separate untyped refund Cell. The other
position's 4,000 units stayed active. Live observations before and after
transfer and closure returned the same pool and reserve Cells. Transfer
used 1,720,728 cycles, 1,076 transaction bytes and 129 witness bytes.
Closure used 1,671,957 cycles, 815 transaction bytes and 129 witness
bytes. Both single-action transactions use the generated position witness,
the upstream SDK signer and node preflight. The node report SHA-256 is
`f2b261ebfcfda7ee8564e14c2af5167246fd36ee065d08fc862664d341e543f2`.

The pool and position ELFs are 120,864 and 104,400 bytes. Their lowering
records are 3,614,163 and 2,381,105 bytes under the current 4 MiB limit.

### Wallet-funded concentrated swaps

The pool pins a fifth deployment hash for the swap receipt Type. The
receipt binds the trade to the live pool predecessor and the wallet's signed
funding. It checks both amount modes and directions, the user's price limit,
the exact wallet payout and change, and the principal and fee deltas. The
pool continues to check reserve balances and the exact predecessor custody.

A swap proof streams up to eight complete nearest-boundary records. Each
crossing binds the updated outside fee growth into the root for the following
step. A descending trade may stop exactly at the signed price limit and
preserve the boundary's right-side liquidity. A following trade can move
across that same boundary. The proof occupies an independent trailing
witness that the standard wallet Lock signs.

The signed CKB-VM fixture executes seven swaps across three consecutive ranges
and collects the resulting fees from all three positions. An independent
quote and per-interval fee calculation agree with the committed price,
liquidity, principal, growth and balances. Both exact-input and exact-output
orders run in both directions with live asset and custody Cells. The
largest successful swap uses 3,891,384 cycles, 7,342 transaction bytes and
4,521 witness bytes. Replacing a boundary with a genuine later opening
fails, as do a shortened proof, a higher signed minimum output and changed
successor price, liquidity or fee growth. A separate run replays all 23 archive
cases from the recorded transaction, dependency and artifact bytes.

The pinned private CKB node commits 33 transactions across the concentrated
pool fixture. The new exact-input swap crosses the live upper boundary,
receives 23 units for 26 and leaves zero active liquidity. The exact-output
swap reverses across that boundary, receives four units for five and restores
4,000 units of active liquidity. Each receipt is later spent by the wallet
to recover its full capacity. The signed swap transactions measure 2,549,058
and 2,877,897 aggregate dry-run cycles, 4,181 and 5,247 transaction bytes,
and 1,323 and 2,389 witness bytes. The receipt ELF is 90,104 bytes and its
independent lowering record is 2,151,400 bytes. The node report has SHA-256
`0da05a5fb3c545d9678a0ed6d2f7cb23f9e0c1460345f7ba5f90bbfdc7885424`.

### Confirmed tick history for live quotes

The [SDK reader](../../../examples/finance_client/concentrated_tick_history.rs)
recovers initialized leaves, outside growth and the exact pool predecessor
from committed blocks. It checks the selected network, the five-component
deployment digest, the full pool Type and Lock, header and transaction
commitments, and consecutive revisions. The first range can be rebuilt from
its committed position output. Later funding witnesses must reproduce both
updates and their intermediate root. The reader derives each swap's side,
amount and limits from the bound receipt, reconstructs the proof for that
transaction's actual coordinate, and checks its successor state.

The synthetic block regression places the pool at nonzero input and output
indices, processes two funding transactions in one block, and replays a
crossing after a branch replacement. It rejects wrong code pins, a changed
funding witness, a changed crossing root and an attempt to read the original
tip through the replacement branch.

The pinned node runs both swaps using an index rebuilt from blocks. On the
second swap it rolls back to the prior committed state, rejects the replaced
tip and re-includes the same signed transaction on a new branch. The two
initialized leaves, the resulting state OutPoint and the resulting root
agree after re-inclusion. Both receipt capacity refunds still commit.
The 34-case replay and settlement node report has SHA-256
`07652f22b2cdd4d70cc7d6f31f9b606f90794bad4da7cc34cb3649c90ef47797`.

### Concentrated tick checkpoints

The SDK atomically stores a canonical checkpoint with the network, pool,
last scanned tip, state OutPoint, inclusion block and sorted tick leaves.
Recovery obtains the saved state from its committed transaction, reads
the balances and root using the selected layout, and rebuilds the tree
against that root. It then scans the canonical suffix and checks that
the resulting pool Cell is live at the selected current tip. The liveness
check queries confirmed state with the transaction pool excluded.

The history test saves a nonempty checkpoint at height 4,095 and
resumes at height 4,097 beyond the full replay limit. The saved state
was created at height 1. Recovery reads exactly heights 1, 4,095, 4,096
and 4,097 and reconstructs the same leaf set. It rejects a corrupted file
and altered leaf data whose checksum was recomputed.

The pinned private node resumes the second swap from the checkpoint
saved for the first. A checkpoint whose cursor omits a committed spend
fails the node's confirmed liveness check. After a rollback the SDK
rejects the replaced branch checkpoint, restores the surviving checkpoint,
and follows the same signed swap into its replacement block. The
two-leaf checkpoint occupies 391 bytes. The 34-case node report has
SHA-256 `7daa15d16e23c241cd72b9335dbda7fdd37bfcf76858163392331bde0e0b1f56`.

### Paginated cold replay

The SDK can start at the pool's creation without a checkpoint and scan to the
selected current tip through overlapping windows. Callers set the maximum
window count and a window size from two to 4,096 blocks. The SDK checks that
the range fits before requesting blocks. Each window inherits the exact
last state OutPoint, revision and tick index. It retains only the previous
boundary block and the current endpoint in addition to the ongoing replay
state. The final pool Cell is checked for confirmed liveness.

The history fixture crosses a 4,096-block window without a checkpoint and
reads all 4,098 block heights once. The resulting index equals the index
recovered from disk. A second test places two funding transactions in a
shared boundary block, confirms each is applied once and rejects a sequence
whose next window belongs to a different branch.

The pinned node uses 23 four-block windows to reconstruct the index for the
first concentrated swap. It compares the direct route's amounts with the
settlement plan in both amount modes, checks the quote's tip, pool predecessor
and root, and then signs and submits the corresponding transactions. The
exact-input route spends 26 units and receives 23. The exact-output route
spends five units and receives four. Each uses 171,700,000,000 shannons of
occupied output capacity. The 34-case node report has SHA-256
`73729597ddc3a23e1f196a65011dc5eda598102c9f293d52349574b6b88195cdcb`.

### Automatic tick checkpoint recovery

The SDK stores tick snapshots in a directory scoped by genesis and the
full pool Type hash. It considers the most recent checkpoints first
and verifies each candidate's recorded cursor on the selected canonical
branch. It reads the saved state from its committed transaction,
reconstructs the tick root and replays the canonical suffix with the
same bounded window reader used for cold replay. The result must match
the confirmed live pool Cell and the selected current tip.

A corrupted file, an orphaned cursor or a cached state that skipped a
confirmed spend can be discarded in favor of an older checkpoint.
When no candidate qualifies, the same window budget applies to replay
from creation. RPC failures and a changed selected tip abort the read.
The SDK retains eight checkpoint files per pool, refreshes them
atomically as the tip advances, and records disk maintenance errors
alongside a successfully verified observation.

The host regression resumes at height 8,192 from a checkpoint at
4,095. It reads the saved state block and each of the 4,098 suffix
blocks once, retaining the same OutPoint, balances and initialized
leaves. A budget of 16 windows of 257 blocks fails before any block
fetch. The node fixtures exercise both a cold quote and a warm quote,
reject a skipped successor and a truncated newer file, and follow
the same signed swap through a rollback and re-inclusion.
[Pinned-node recovery command](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

Both receipt deployments spend 26 units for 23 on the cold quote
and five for four after restoring from disk. Each crosses tick 4,156.
After rollback, each deployment reconstructs its own authenticated tick
root and live OutPoint from the re-included transaction. The signed
transactions and ELFs match the prior runs that used explicit checkpoints.
The mixed split Developer lane also retains its earlier signed bytes and
ELFs, with ten cached successor observations across its five trades.

Both Developer runs emitted zero independent sidecars. Four settlement
reports reproduced from frozen source. All 13 Architect ELFs passed
standalone production verification with source verification.

| Receipt deployment | Committed transactions per assurance mode | Authored Script groups per mode | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | ---: | ---: | --- | --- |
| Split | 44 | 196 | `8c482c940d54dc45543c39a42b55021ddc21a93dce7c88086e14554913590469` | `ac2dc43c8bd5befd8c4875c055a5b665745ffb23671db16b6c4de6b5abbbefdf` |
| Unified | 43 | 194 | `fda658f175fd5f096973f9623c72129c28f2065025c52b2d32b99e1a6a145131` | `141cea2294bdb7cb180049452e0c9eb254ba39ad2027dee39543969f6e9603b3` |

The mixed-split Developer node report SHA-256 is
`72e065e2f668539b33289d5a12c0d1d8a751971de8965dcbd0d4fb1746e75d06`.

### Prefunded concentrated swap batches

One signed CKB transaction can settle two trades against distinct
concentrated pools that share an asset pair. The SDK assembles the generated
entry witnesses and signed trailing proofs at each trade's global input and
output coordinates. It rejects overlapping witness slots. The separate pool
and receipt Type groups bind each trade to its predecessor, reserves,
wallet input, payout and refund. Both trades use the same owner's Lock and
their own prefunded inputs.

The CKB-VM fixture creates both pools from actual asset issuances, opens two
positions in each and settles one exact-input and one exact-output order.
An independent quote computes the expected token deltas for each pool and
the closing wallet holdings. The transaction executes in 4,258,848 cycles,
uses 9,930 serialized bytes and carries 4,773 witness bytes. Both pools
advance once. The VM rejects exchanged proofs, redirecting the second
payout and removing the second receipt while retaining its swap outputs.
A fresh CKB-VM run replays all 13 archived cases, including the three rejects.

The pinned node funds another pool with the same two assets and commits the
batch after ProtocolBundle preflight. The node records 12 compiled Script
groups and independently verifies the wallet signature. The two trades
spend six units of B for three of A and five units of A for three of B.
Re-reading the wallet outputs shows the expected net debits of two A and
three B. Both pool successors share the transaction hash and preserve
their separate pool identities. The batch measures 3,420,419 aggregate
cycles, 7,835 transaction bytes and 2,641 witness bytes. The complete
37-case node report has SHA-256
`b1855abce368489a59e00875c3f0ef08f5b14b99d4f22f0f03f78642381788ff`.

The prefunded profile uses a distinct pool state and funding Cell for each
trade. A separate same-pool receipt mode binds two orders to one predecessor.

### Ordered swaps and wallet credit within one pool

The receipt retains its exact pool, owner and origin bindings. The second
order starts from the price, tick root, liquidity and fee growth derived
by the first order. Each order has its own price and amount limits and at
most eight authenticated tick steps. The receipt checks wallet funds and
pool reserve limits after each order. Both real reserves and the pool state
advance together in one transaction. The pool revision advances once.

The original swap-only VM case starts with zero asset A, crosses two boundaries in
each direction, and uses the first order's credit for the second. An
independent quote reproduces both orders and the closing balances.
The receipt rejects a false first-order tick, a claimed unfunded input,
an excessive second-order input and an order using wallet credit before
that credit exists. The successful transaction uses 4,636,812 cycles,
9,562 transaction bytes and 6,741 witness bytes. The receipt ELF occupies
112,160 bytes and its independent lowering record occupies 2,649,184 bytes.
A fresh CKB-VM context replays all 12 signed cases in the transcript archive.

The original pinned-node case confirms the first order spending 47 B and receiving 44 A.
The second spends 5 A for 4 B. Starting with zero A leaves 39 A after both
orders. The SDK reconstructs the same final state and complete tick index
from confirmed blocks. The transaction consumes 3,350,047 cycles and uses
6,401 transaction bytes and 3,543 witness bytes. The full 38-case report has
SHA-256 `9ff7e993af42441adacbce734b27d88d12ba75ca9cbaabffd198d33d739e83fe`.

### Donations before, between and after swaps

The same wallet can fund a donation at each of the three stages. The
receipt uses the pool's active liquidity at the time of each donation to
increment the corresponding global Q64 fee growth. The next swap carries
that growth into its crossing proofs. The pool Type continues to bind the
single custody predecessor and the final reserve Cells.

The signed VM case donates `(0 A, 700 B)` before the first swap,
`(23 A, 17 B)` between the swaps and `(13 A, 29 B)` afterwards. The
wallet starts with zero A. Moving the intervening A donation before the
first swap fails the wallet balance check. Moving it past the second swap
keeps the same aggregate wallet balances and fee inventory but changes
the tick root and fee growth. The receipt rejects the reordered witness
when paired with the original final state. An independent quote checks
both trades and all three donations. The signed case takes 4,731,322
cycles, 9,610 transaction bytes and 6,789 witness bytes. Its receipt ELF
is 125,872 bytes and its independent lowering record is 2,905,574 bytes.
All 13 signed archive cases replay in fresh CKB-VM contexts.

The pinned CKB node funds an adjacent range before the transcript so the
first swap can cross into a second active range. The wallet donates 7 B,
swaps 49 B for 44 A, donates 3 A in the second range, swaps 7 A for 4 B,
then donates 1 A and 2 B in the original range. It finishes with 33 A and
988,493 B. The SDK rebuilds the final tick root and revision from
confirmed blocks. The committed transaction uses 3,772,645 cycles,
7,515 transaction bytes and 4,657 witness bytes. The 39-case node report
has SHA-256 `0a8cd1249de1a5c8429cd8e4c162040623c18966f0850e1c3e0386161fd6ca2d`.

The donation profile covers two swaps, donations while a range is
active and balances under one wallet Lock.

### Signed delegated payment in an ordered pool

The bounded delegated receipt binds two orders to one pool transition.
Both wallet input groups use the exact CKB SighashAll Lock and sign the
same trailing proof. Only the first order's realised proceeds can fund
the declared payment. The receipt caps the payment at the second
order's actual input and recomputes each wallet independently. Code
selection at pool genesis activates the delegated receipt. The ordinary
two-owner receipt retains independent funding for each order.

In the signed cross-tick fixture, the second wallet supplies zero
tokens. The first order receives 1,458 A and uses 1,037 A to pay for the
second order. The first wallet closes with 421 A and 48,213 B. The
second wallet closes with 1,050 B. The transaction uses 8,524,362
CKB-VM cycles, 10,276 transaction bytes and 6,951 witness bytes. Missing
owner signatures, redirected output, absent payment, unpaid debt and
overpayment all reject. The implementation uses the existing
transaction views, integer checks and generated receipt entry.

The two private-node assurance runs commit the same signed transaction.
The payer trades five B for three A and authorizes two of those A for
the second wallet's purchase of one B. The final wallets hold
`[1 A, 6 B]` and `[0 A, 1 B]`. The node measures 6,946,416 cycles,
7,115 transaction bytes and 3,753 witness bytes. It rejects the
re-signed candidate that supplies one A less than the required payment.
Confirmed replay reconstructs the same revision and tick root. The
paired checker reconciles both wallets and the reserve totals, replays
the frozen Developer bundle and independently verifies seven
Architect ELFs with source bindings.

| Assurance | Node report SHA-256 |
| --- | --- |
| Developer | `fc0785eae25c813691bfe92d6f87c2e568ad8ca58b1d7bae00c40939ef522c41` |
| Architect | `8e2c985e9412cfe9186ca701748aa3fcff2bac4d66ded82f82867d39789073ba` |

Rebuilding the ordinary `verify` entry with the same pinned compiler and
flags after adding delegated settlement grew its ELF from 161,464 to
165,968 bytes. The entry rejects delegated modes before calling the shared
swap evaluator. Constant branch lowering alone reduced the new ELF to
165,912 bytes because the backend still emitted the unreachable blocks,
including the SighashAll constant.

The compiler now propagates the ordinary entry's checked `0..=23` mode
range into the shared evaluator and drops the unreachable blocks. It
joins bounds from every reachable call site, forgets facts on writes,
and preserves the original resolved effect contract and protected
proof sites. The independent checker verifies both ELFs and the exact
locked source set with its existing requirements. The deployment, receipt
format and custody authorization use the same source. The compiler
change requires no grammar or package-resolution changes.

| Entry | v341 ELF bytes | v342 ELF bytes | SighashAll constant in v342 |
| --- | ---: | ---: | --- |
| Ordinary `verify` | 165,968 | 161,520 | Absent |
| Delegated `verify_delegated` | 165,968 | 165,688 | Present |

The Developer and Architect builds of `verify` emit byte-identical
ELFs from the same frozen lock. The Developer build reports that
independent assurance was not requested. Architect production admission
checks the ELF and all seven locked source units.

The pinned CKB 0.207.0 node confirms 45 commits for each entry and
rejects the unpaid delegated settlement before submission in both
assurance modes. Each pair agrees on the bytes of its seven deployed
ELFs and signed transactions, the available cycle counts and the closing
wallet balances. The two-wallet ordinary transaction uses 7,000,255
cycles, 7,208 transaction bytes and 3,745 witness bytes. The delegated
transaction keeps its v341 wallet balances, 7,115 transaction bytes and
3,753 witness bytes. Its cycle count falls from 6,946,416 to 6,922,718.
The two Developer bundles replay from frozen sources. Standalone
production checks verify all seven Architect ELFs in each lane.

| Node lane | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Ordinary two-wallet settlement | `516a449f810e25a702d9554a13ac9d0557b0eadcc809930f972dca7bcafea3fe` | `116fe92be13638b97c8e467ff125a04644811868072607eb4eb54be8cbf46ec6` |
| Delegated payment | `13eff90d845646740ec6e9971eced47eeb542516ba7fd5063f9434f145fd7434` | `f4e2043f98960bb33ccd73ada3df8b7363eca3339a13d8b9d004cb72196b6382` |

[Receipt ABI and reproduction](../../../examples/finance/concentrated-swap/README.md#pay-the-second-order-from-first-order-proceeds)

### Signed positive-credit forfeiture

The opt-in concentrated receipt executes two independently funded orders
and applies a signed forfeiture to each owner's realised output. Receipt
modes 28 through 31 select the first order's direction and amount mode.
The two original wallet funding pairs use the exact CKB SighashAll Lock.
They sign the extended tape, including its version and both forfeiture
amounts. Each owner can surrender up to what their own order actually
earns. The receipt requires both swap obligations to settle from the
original funding and credits only the surrender amounts to the pool's
idle surplus. The same asset reserve retains the tokens. The swap's price,
tick root, principal, active liquidity and LP fee accounting follow the
ordinary execution of the two orders.

Selecting the new receipt ELF at pool creation activates the profile.
The SDK derives both exact wallet outputs and the new reserve totals.
The confirmed history reader reconstructs the same transition from the
receipt, ordered tick paths and the signed terms. The extended terms use
the existing entry ABI and trailing witness transport. Package resolution
and independent artifact admission use their existing contracts.
[Receipt layout](../../../examples/finance/concentrated-swap/README.md#forfeit-earned-credit-to-the-pool-surplus)

Each receipt entry supplies its exact maximum mode to the same helper.
The v342 compiler tracked the argument's value and lost it when the
helper compared the receipt mode with that variable. As a result, all
three frozen builds emitted the full 170,736-byte evaluator. Cache
generation v343 uses an exact unsigned operand as the comparison bound
and recomputes the same resolved effect contract before pruning.
Regression cases cover a nonconstant range and an assignment to the
bound variable after the comparison. All three builds pass the same
independent admission requirements on identical locked source.

| Selected entry | v342 ELF bytes | v343 ELF bytes |
| --- | ---: | ---: |
| Ordinary | 170,736 | 162,528 |
| Delegated payment | 170,736 | 166,720 |
| Credit forfeiture | 170,736 | 170,736 |

The ordinary ELF contains no extended wallet signature constant.
It is 1,008 bytes larger than the previous round's ordinary ELF, which
was measured before adding the forfeiture source.

The signed CKB-VM fixture crosses two initialized ticks in each order.
The pool retains 257 A and 19 B relinquished by their owners, and the
transaction uses 8,590,584 cycles, 10,393 transaction bytes and 6,967
witness bytes. The fixture rejects unsigned orders, zero terms, an
excess forfeiture even when the wallet has matching opening funds,
and reclassification of the retained assets as LP fees.

The pinned node's v343 transaction trades five B for three A and two
A for one B. The respective owners leave two A and one B in idle
surplus. Their final wallets hold `[1 A, 6 B]` and `[2 A, 0 B]`.
The committed execution measures 6,967,358 cycles, 7,131
transaction bytes and 3,769 witness bytes.

Each assurance run committed 45 transactions and rejected the signed
candidate that exceeded the first order's earned credit. Both runs
emitted the same deployed ELFs and signed transactions. The paired
check independently derives the wallet costs and payouts from the
reserve flows, verifies the exact increase in idle surplus and checks
the native fee. It replays the Developer bundle from frozen sources
and verifies seven Architect ELFs with their sources. The v342 and
v343 opt-in runs also agree on the deployed ELFs, signed forfeiture
transaction and per-owner balances.

| Assurance with v343 | Node report SHA-256 |
| --- | --- |
| Developer | `6350d8a58389a55f5e17f4a666b6366d67f9dd6b185ff1038df1d20a5bdea4b1` |
| Architect | `53500780ac05edc162e2d3e14126540e58910ed9301efabea347bedf86102bd5` |

### Quotes for swaps and position funding in one pool

The [range settlement SDK](../../../examples/finance_client/concentrated_range_settlement.rs)
builds a quote for a swap followed by a deposit, or a withdrawal followed
by a swap and redeposit, against an existing position. Each stage uses
the preceding tick root, principal, fee growth and wallet balances.
The SDK accrues fees at the old liquidity before changing the position's
share. A position reopened after a full withdrawal starts from the new
inside-growth checkpoint and retains the fees it already earned. The same
funding calculation supplies principal and authenticated leaf updates for
the private-node fixture's ordinary signed liquidity changes. All 39
node cases retain their prior cycle counts, transaction sizes and witness
sizes. The report has SHA-256
`1c18186e4822b7e73fe251ab77df8315623c46d9e52065d6642dbc7380be8013`.

The quote regression starts from pool and position Cells produced by
signed CKB-VM transactions. An independent swap model and integer funding
equations check the stage amounts and closing balances. The withdrawal
case starts with zero wallet balances and uses its released principal to
pay for the swap. The SDK rejects a spend before funding, an oversized
withdrawal, an underfunded deposit, and a mismatched owner or pool.

An on-chain prototype that inlines both funding checks emitted a
4,503,252-byte lowering record, above the independent checker's 4 MiB
limit. Sharing the funding check across a bounded loop exposed `E2105`
in a fixed record constructed with a widening cast. The backend wrote
both limbs of the `u128`, while executable-surface analysis saw only the
source's eight-byte width. The analysis now records the destination as
fully initialized for unsigned word extensions. A packed-record hash
regression checks independent artifact validation and CKB-VM execution
with and without optimization. It accepts a zero high limb for runtime
values from zero through `u64::MAX` and rejects a forged nonzero limb.

The first executable loop prototype emitted a 4,918,820-byte lowering
record. Separating the swap and funding entries gives each Type its own
checked artifact. The concentrated pool deployment pins both code hashes.
The swap receipt authenticates the actual transfer amounts and the
post-swap price, tick, liquidity, tick root and fee growth. The funding
receipt checks the two boundary updates and position accounting at each
funding operation. Both receipts bind the same predecessor and owner and
consume the same signed witness. The swap and funding lowering records
are 3,606,953 and 2,367,900 bytes. The Position and Pool ELFs are 106,296
and 127,816 bytes, within the existing 104 KiB and 128 KiB bounds. The
Position uses the hash of the recorded deployment preimage and checks its
embedded code digest against the actual receipt Type.

| Signed CKB-VM sequence | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Swap then deposit the proceeds | 3,362,899 | 6,621 | 2,959 |
| Withdraw, swap, then reopen the position | 3,920,832 | 7,985 | 4,323 |

The withdrawal case starts without either asset in its wallet inputs.
It closes the position's old range liquidity, trades using released
principal, and reopens the position with 512 liquidity. The SDK checks
that its previously earned fees survive. The transaction tests reject
altered funding openings, swap midpoint and wallet openings, and absent
or mismatched receipt groups. The independent archive runner replays 30
cases from frozen artifacts and signed bytes in fresh CKB-VM contexts.
The tick history reader reconstructs the successor and initialized leaves
from the signed transactions in both sequences.

The pinned CKB node committed 42 transactions. The first mixed transaction
spent 5 A for 4 B and used 3 B to add 256 liquidity. It took 3,384,556
cycles, 6,658 transaction bytes and 2,959 witness bytes. The next
transaction started with neither asset in its wallet, withdrew 1,814
liquidity, spent 5 B for 3 A and added 256 liquidity. It took 4,023,203
cycles, 8,022 transaction bytes and 4,323 witness bytes. Reading confirmed
blocks recovered the committed pool and initialized ticks at revisions 5
and 6. The node report has SHA-256
`afa2261fab6e5f1934cb235e0961601975fd660b181676ebd1011d18efac8b32`.

The fixture deploys the two code groups in separate transactions. Placing
all seven code Cells and the fixture wallet Cells in one transaction
produced 542,921 bytes, above the pinned node's 512,000-byte admission
limit. The split deployment measured 436,528 and 106,831 bytes. The SDK
loads code by exact CellDep and uses the named entries from both artifacts.
The original Position probe using `hash_pair` returned `V2420`. A minimal
entry reproduced it by combining `hash_pair` and `ckb::hash_data_packed`.
The compiler now packs the ordered pair into 64 bytes and uses the
existing checked raw memory hash. The same minimal entry and linked
Position probe pass production compilation. Tests verify both input orders
and reject a digest from reversed inputs, with and without optimization.
The standalone pair probe's ELF grows from 9,416 to 10,056 bytes. The
linked Position alternative emits 107,232 bytes, so the deployed Position
keeps the span-based check within its existing 106,496-byte budget.

#### Matched range receipt architectures

The two-Type deployment uses `verify` and `verify_funding`. The one-Type
deployment uses `verify_unified`, which runs both checks over the same
signed tape. In both deployments, the pool and Position bind the exact
receipt code and predecessor. The funding check uses the same proof for
principal, fee checkpoints, active liquidity and both tick updates. The
SDK uses the same funding and quote logic for both, and the history reader
replays the authenticated ticks against each deployment's confirmed root.

The existing verifier limits apply to both. The current unified executable
initially exceeded the lowering record budget. The compiler now omits empty
machine-block inventories in large records, and the checker restores and
validates the full block set. A separate catalog fix omits the entry-only
actions and locks of dependencies when they would exhaust the 128-callable
bound. This profile uses Edition 2027 and the current frozen package format.
[Assurance changes](ARTIFACT_ASSURANCE_ARCHITECTURE.md#admission-for-the-current-range-settlement)

| Signed CKB-VM sequence | Architecture | Cycles | Transaction bytes | Witness bytes |
| --- | --- | ---: | ---: | ---: |
| Swap, then deposit | Two Types | 3,400,134 | 6,621 | 2,959 |
| Swap, then deposit | One Type | 3,302,041 | 6,234 | 2,915 |
| Withdraw, swap, then reopen | Two Types | 3,955,608 | 7,985 | 4,323 |
| Withdraw, swap, then reopen | One Type | 3,838,511 | 7,598 | 4,279 |

The fixtures use the same initial holdings, signer, limits and independent
funding equations. Both agree on stage amounts, wallet balances, principal,
position liquidity, accrued fees and every initialized tick. The four
signed archives contain 32 accepted and 32 rejected transactions. The
independent archive runner reproduced all 64 outcomes from frozen bytes.
Both reject altered proofs, mismatched receipts and redirected wallet
outputs. The split variants also reject an absent or unrelated companion Type.

The one-Type architecture saves one receipt output, one code dependency
and one entry witness in each measured settlement. Its 223,064-byte receipt
ELF combines the checks in the 157,896- and 101,184-byte split ELFs. Its
4,023,250-byte lowering record fits within the same 4 MiB per-artifact limit
as the split records of 3,582,677 and 2,278,584 bytes. The split entries
continue to support separate deployment and verification of the two checks.
[Matched fixture](../../../tests/support/finance_concentrated_range_settlement.rs)

The original Architect runs used the same pinned SDK and CKB binaries
and committed both mixed cases in each architecture. Both runs independently
verified the deployed ELFs and reconstructed the post-settlement tick roots.
The balances and Position data match after accounting for the
deployment-specific identifiers. Dry runs and
transaction-pool admission agree on every cycle count in the table.

| Committed CKB transaction | Architecture | Cycles | Transaction bytes | Witness bytes |
| --- | --- | ---: | ---: | ---: |
| Swap, then deposit | Two Types | 3,386,424 | 6,658 | 2,959 |
| Swap, then deposit | One Type | 3,308,088 | 6,271 | 2,915 |
| Withdraw, swap, then reinvest | Two Types | 4,053,152 | 8,022 | 4,323 |
| Withdraw, swap, then reinvest | One Type | 3,961,491 | 7,635 | 4,279 |

The two-Type run confirmed 44 transactions and the one-Type run confirmed
43. The extra transaction deploys the separate funding verifier. All other
case names and their order match. An earlier one-Type run exposed a
split-specific output assumption in the final two-wallet step. The builder
now passes the committed pool, reserve and wallet OutPoints directly.
Both corrected runs confirm the same final orders, wallet balances and
pool revision. The two-wallet step took 7,017,823 cycles with two Types
and 7,027,287 with one Type. The mixed-settlement cycle reductions in
the table apply to the two transactions that use the joint quote and
funding proof.

The split report SHA-256 is
`794f52b83cea4293bf18eb7f7deec2bc064c74fc738822793713f5841925e923`.
The unified report SHA-256 is
`d511c83a6de8d84adebdf6bf867f3bc483225f3615e8aee56b41d804b495f080`.
The later paired acceptance runs reproduced all 44 signed transactions
for two receipt Types and all 43 for one receipt Type in both Developer
and Architect modes. Each pair matched exact ELF and signed-transaction
bytes, fees and cycle counts. The two receipt designs again agreed on
the stage amounts, wallet balances, liquidity and revisions. Each
node reconstructed its deployment's confirmed tick roots. Both Developer
runs produced zero independent sidecars, and a captured withdrawal,
swap and reinvestment replayed from locked source in each design.
All 13 Architect ELF outputs passed standalone production verification
against those frozen sources.
[Node fixture](../../../examples/ckb-sdk-builder/README.md#comparing-the-range-receipt-types) · [Paired report digests](#integration-acceptance-criteria)

#### Matched Position hash implementations

The comparison uses compiler revision `ffc7df2df` and changes only the
deployment digest expression within the Position package. Repeating the
test at `199836fb0` reproduces the same bytes, cycles and results. Both
expressions hash the same 64 receipt bytes in the same order. The pair
version reads each 32-byte field and uses the
compiler's checked fixed-preimage path. The span version reads the
contiguous field range. Each deployment pins its actual code hashes and
compiles every package with the same Rust and CellScript build settings,
frozen dependencies and independent artifact checker. The signed CKB-VM
fixtures share transaction roles, admission predicates, position accounting,
and resource limits. Rebinding the pool identity changes its committed root.
The replay checks each actual root and the comparison checks the same
initialized leaves and settlement amounts. Both deployments pass the two
signed mixed operations and return the expected rejection outcomes on
seven existing invalid variants per operation.

| Measurement | CellData span | Ordered Hash pair |
| --- | ---: | ---: |
| Position ELF bytes | 106,296 | 106,704 |
| Position lowering record bytes | 2,451,834 | 2,456,258 |
| Swap and deposit cycles | 3,373,982 | 3,403,267 |
| Withdraw, swap and reopen cycles | 3,934,895 | 3,907,378 |

The two operations use 6,621 and 7,985 transaction bytes and 2,959 and
4,323 witness bytes in either deployment. Both meet the fixture's
10,000,000 cycle, 12,288 transaction-byte and 8,192 witness-byte limits.
The span fits the 106,496-byte Position limit. The pair is 208 bytes over
that limit and saves cycles in the withdrawal sequence. The deployment
retains the span. The old `V2420` failure was a compiler and verifier
integration defect. After that repair the difference is in the cost of
reading and materializing the same data. Both versions use the same
receipt and authorization design.

```bash
cargo test --locked -p cellscript --test finance_concentrated_pool \
  compare_position_deployment_hash_implementations -- --ignored --nocapture
```

### Independently funded orders against one pool

The [paired receipt profile](../../../examples/finance/concentrated-swap/README.md#two-independent-owners-against-one-pool)
settles each of two orders against its own wallet. The first trade closes
its wallet before the verifier reads the second opening balance. The
second trade starts at the first trade's price, tick root and fee growth.
Each order spends Cells bound to its full Lock and receives both asset
outputs at its own coordinates. The exact asset Type hashes come from the
live pool key. One pool revision covers both orders and a third signer can
provide separate fee capacity and receive change.

The independent swap model replays both orders and each owner's debits
and credits. The signed VM case crosses two ticks in each direction and
settles `(1,458 A, 48,213 B)` to the first wallet and `(48,366 A, 1,050 B)`
to the second. It takes 8,515,264 cycles, 10,369 transaction bytes and
6,943 witness bytes, including both wallet signatures and the fee payer
signature. It rejects a switched payout Lock, a conserved aggregate that
uses the first wallet's credit to fund the second, and a transaction
without the second wallet signature. A fresh CKB-VM context replays all
11 archived cases from frozen artifacts and signed bytes. The 157,592-byte
swap ELF has a 3,726,848-byte lowering record, within the independent 4 MiB
admission limit.

The pinned private node committed all 44 fixture transactions. In the
three-signer pair, the first wallet starts with 11 B and receives 3 A for
5 B. The second starts with 4 A and receives 1 B for 2 A. The final
wallets hold `(3 A, 6 B)` and `(2 A, 1 B)`. The pair takes 7,018,712 cycles,
7,208 transaction bytes and 3,745 witness bytes. Dry run and transaction
pool admission charge the same cycles. Confirmed-block replay recovers
revision 7 and the exact tick root. The node report has SHA-256
`c9f3394919460fb3c7462e3ba3798065081797f610c84bbbbf911c89658cdaf7`.

### Fully backed typed-asset claims

The claims Type uses the same Data2 code for the vault and claim groups.
The vault's complete Type hash identifies the claim class and commits the
asset, chain domain and origin. The continuing custody Cell is the exact
sibling of the spent vault. Its amount equals the total outstanding claims.
The revision and both custody capacities are checked at every update.
Transfers conserve the full claim Type's group total. Mint and release
transactions check the difference in group totals against the vault's
supply change and the actual asset payment. A full release returns the
claim Cell's capacity to its actual input Lock, including when another
recipient receives the underlying asset. The protocol keeps its two
custody Cells live when supply reaches zero.

The signed CKB-VM fixture uses two underlying Types, two holders and
three vaults. It exercises the issue, transfer, split, merge, partial
redemption and payment paths. It checks that a reserve with the same
balance from another vault cannot back an issue. It rejects unbacked
supply, burns without release, claims charged to another asset or vault,
and release without the holder signature. The independent ledger
reconciles the live state, claim fragments and wallet balances. The
51,904-byte executable has a 1,206,599-byte lowering record. All 20
archive cases replay in fresh CKB-VM contexts.

| Signed CKB-VM operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Deposit with asset change | 1,847,023 | 1,852 | 205 |
| Deposit the entire funding Cell | 1,825,328 | 1,618 | 189 |
| Transfer and split | 1,698,746 | 1,310 | 161 |
| Merge | 1,655,497 | 842 | 129 |
| Partially redeem and keep claim change | 1,859,240 | 1,852 | 205 |
| Pay another owner and refund claim capacity | 1,844,612 | 1,751 | 205 |
| Redeem the last outstanding claim | 1,840,667 | 1,751 | 205 |

The pinned private node committed ten transactions. In the direct
exchange, two holders sign one transaction which burns 50 units of the A
claim and 75 of the B claim. The real reserves release the matching assets
to the two counterparties. This transaction takes 3,729,565 cycles, 3,318
transaction bytes and 394 witness bytes. After a further redemption the
live reserves and outstanding supplies are 300 A and 325 B. That last
holder also recovers 100,000,000,000 shannons from the closed claim Cell.
The node report has SHA-256
`864efbfa348811bfa9ccb66b39501a7ee95971a0db869465600aa04543488202`.

#### Claim-funded constant-product swaps

The same signed transaction decreases the claim and its vault reserve,
increases the matching pool reserve, and transfers the bought asset from
the pool to the holder. The claim verifier admits an explicitly bound pool
Lock deployment, checks both reserve deltas against the exact adjacent pool
transition, and preserves the claim Cell's capacity in the residual claim
or refund. The existing pool verifier checks the price, the actual reserve
siblings and unchanged LP supply through its composed-swap entry. This
uses the current source grammar and the existing Cell and witness layouts.
The deployment source binds the compiled pool Lock data hash before
`cellc lock` freezes the claim package.

Both directions execute signed CKB-VM transactions against the independent
integer model. Selling 1,234 A leaves a backed residual claim of 766 A.
Selling the entire 4,321 B claim returns its capacity and leaves the B
vault at zero supply. A second pool for the same pair keeps its live state.
The verifier rejects an incorrect recipient, a payout split to underpay
the selected output and a successor from that unrelated pool.

| Signed CKB-VM operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Claim-funded exact-input A for B | 3,237,755 | 3,421 | 401 |
| Claim-funded exact-input B for A | 3,212,776 | 3,320 | 401 |

Both swaps pass the formal ProtocolBundle checks and reproduce the signed
bytes through the CKB adapter. All 17 cases in the new archive replay in
fresh VM contexts. The archive identity is
`040bac36f87eee18d50071d7bb30466c8fcaa2c853730cdc4e40287edbf3e074`.

The corresponding private-node lane opens a genuine constant-product pool
after the direct exchange. Alice sells 123 A from her remaining claim,
leaving a backing balance of 177 A. Bob sells his entire 325 B claim,
leaving the B vault at zero. The harness reads each confirmed vault,
pool reserve and holder payout through the node. Both signed transactions
use the generated ProtocolBundle and preserve the bytes checked by the
node. The dry-run and transaction-pool cycle counts agree.

| Confirmed private-node operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Claim-funded sale of 123 A for B | 3,202,683 | 3,458 | 401 |
| Claim-funded sale of 325 B for A | 3,230,421 | 3,357 | 401 |

The report SHA-256 is
`98a21ba0ca3849bc9fcb7a604844d40f279daf62e18a61aeda70462d50deca4f`.

The swap feature also exposed an artifact-size optimization opportunity.
The checked ELF is 65,640 bytes with either a bound pool hash or a zero
hash. Both builds retain 2,023 lowering blocks and 79 syscall sites.
Before the swap path was added, the claims ELF was 51,904 bytes.
Propagating a fixed `Hash` result from the linked deployment function
would let the compiler prove the optional branch unreachable for the
zero binding and remove its code. The current package keeps a single
explicit deployment hash and accepts the measured size increase.

#### Claim-funded liquidity deposit

The constant-product Lock's composed deposit mode checks the same
proportional quote, conservative rounding and minimum LP amount as its
wallet deposit. It also verifies the new LP Cell against the actual pool
configuration and the selected holder Lock. Each vault check binds its
debit to the corresponding pool reserve increase and checks the shared LP
credit against the actual claim input Lock. A claim is
retired only for the amount reclassified into pool principal, and unused
units remain backed in the original vault. A fully used claim returns its
storage capacity.

The signed VM fixture starts with 100,000 A and 500,000 B in the pool. The
independent integer model gives 2,236 LP shares for 1,000 A and 5,000 B.
The transaction leaves 5,000 B as a backed claim and refunds the entire
A claim Cell's capacity. The verifier rejects a different LP recipient,
a higher LP minimum, and an attempt to account for a short vault debit
using a separate wallet Cell. The last construction balances both actual
asset Types and reaches the claim policy.

The local ProtocolBundle reproduces the signed transaction bytes. Its
13-case archive replays in fresh VM contexts with identity
`664b5620ce0ede8d31b4d6d4009f0304793a8d0751293b3b11b624fc2af9ece8`.

| Confirmed operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Signed CKB-VM fixture | 3,693,869 | 4,466 | 505 |
| Pinned private node after two signed swaps | 3,669,318 | 4,503 | 505 |

The private node's pool price reflects the preceding trades. The confirmed
deposit moves 1,000 A and 4,993 B into the pool and mints 2,234 LP shares.
RPC reconciliation reads final pool reserves of 101,059 A and 504,706 B
and remaining vault supplies of 177 A and 5,007 B. Cycle counts agree at
dry run and transaction-pool admission. The report SHA-256 is
`1f4d775e67557ef454606fe50bb339bc60f096d8d891663948c75fbc1e62e45f`.
Compared with the preceding private-node deployment, the pool Lock grows
from 98,480 to 100,136 bytes and the claim Type from 65,640 to 80,128 bytes.

#### Native CKB custody claims

A native vault holds claim backing as CKB in the same Cell as its state.
Its full capacity equals measured occupied capacity plus outstanding
supply, with both quantities expressed in shannons. Its Type binds the
network and the opening OutPoint. The vault keeps its occupied capacity
at zero supply. Ordinary CellScript reads the actual occupied-capacity
field on both input and output Cells. [CKB Cell Model](https://docs.nervos.org/docs/ckb-fundamentals/cell-model)

The signed CKB-VM fixture deposits 600 CKB, transfers a 200 CKB claim
to a second holder, and redeems 125 CKB to the first holder, 75 CKB to
the second holder, and 400 CKB to the first holder. The independent
ledger counts only the available capacity of the payout Cells as the
redeemed amounts. A separate funding Cell contributes each payout's
occupied capacity. Full redemption returns the claim Cell's original
142 CKB under the holder Lock. The final empty vault retains 226 CKB.
The signed cases reject unfunded issuance, fees taken from the
deposit's funding role, underpayment by one shannon, a reduction in
the vault's storage, a redirected claim-capacity refund and an absent
holder signature.

All 16 native claim archive cases replay in fresh CKB-VM contexts.
The archive identity is
`b79f210a3dd7e45c7cd7ed85f55ea3512e3ecc16f378657f5376538070d43dc4`.

| Signed CKB-VM operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Open at occupied capacity | 1,711,509 | 882 | 129 |
| Issue a claim for 600 CKB | 1,777,423 | 1,365 | 189 |
| Transfer a 200 CKB claim | 1,666,985 | 1,076 | 145 |
| Redeem 125 CKB to a second Lock | 3,400,484 | 1,478 | 258 |
| Redeem 75 CKB and refund claim capacity | 1,771,168 | 1,308 | 189 |
| Redeem the final 400 CKB | 1,790,458 | 1,308 | 189 |

The pinned private node confirmed nine transactions for the native
claim lifecycle, including three payout-storage preparations. The
confirmed capacity journal matches 525 CKB paid to the first holder and
75 CKB paid to the second holder. It reports zero remaining claim supply
and 226 CKB of vault storage. This deployment uses a 90,992-byte claim
Type ELF, compared with 80,128 bytes before native support. The report
SHA-256 is
`8b4d81eda71076c5bbb6da6e7b387ea5151504fb3b40ab635d509a0e8c7142bf`.

| Pinned-node operation | Dry-run and transaction-pool cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Issue a claim for 600 CKB | 1,765,061 | 1,513 | 189 |
| Redeem 125 CKB to a second Lock | 1,786,083 | 1,557 | 189 |
| Redeem 75 CKB and refund claim capacity | 1,780,543 | 1,456 | 189 |
| Redeem the final 400 CKB | 1,760,137 | 1,456 | 189 |

#### Native CKB pool custody and LP settlement

The pool uses an untyped native reserve Cell guarded by the deployed
reserve Lock. Its data declares the pool Type, controller Lock and
shannon amount. The pool checks the exact preceding sibling OutPoint.
It binds usable principal to the amount above measured occupied
capacity, verifies the equation on input and output, and preserves
reserve storage. The paired token retains its exact Type and supply
checks. The native profile admits wallet swaps, deposits and withdrawals
with a fixed reserve shape.

The independent integer model starts with 500 CKB and 500,000 token units.
Signed VM cases cover both directions and amount modes, followed by
proportional LP minting and two withdrawals of the new holding. They
reject a reserve funded one shannon short, a short payout, substitution
of an unrelated equal-looking reserve, an exact-output debit exceeding
the signed maximum, and redirection of the closed LP Cell's capacity.
All 18 archive cases replay in fresh CKB-VM contexts. The archive
identity is
`3e3988c7fe191814b1886b99841f257f92aa27d1e69819c181fd532f8f63c0dd`.

The pinned private node committed all eight pool transitions. Every
confirmed balance and LP supply agrees with the independent model. The
native reserve occupied 18,500,000,000 shannons throughout. The LP deposit
minted 2,495,794 shares. After both withdrawals, the new holder's LP
balance was zero and pool supply returned to 158,113,883 shares. The
pool held 50,681,697,345 tradable shannons and 493,403 token units. The
matched deposit and withdrawal rounding left one shannon and two token
units in the pool. The transaction capacity report accounts for fees of
100,000,000 shannons per pool transaction separately from the reserve
changes. The two node cycle measurements agree.

| Pinned private-node operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Initialize the pool | 2,948,881 | 2,926 | 345 |
| CKB for token, exact input | 2,980,967 | 2,438 | 313 |
| Token for CKB, exact input | 2,974,511 | 2,438 | 313 |
| CKB for token, exact output | 2,966,390 | 2,438 | 313 |
| Token for CKB, exact output | 2,970,100 | 2,438 | 313 |
| Deposit and mint LP shares | 3,075,307 | 2,736 | 329 |
| Withdraw part of the LP holding | 3,039,976 | 2,692 | 329 |
| Withdraw the rest of the LP holding | 3,021,642 | 2,394 | 313 |

The checked pool ELF is 103,160 bytes, compared with 100,136 bytes
before native custody and wallet exact-output support. The report
SHA-256 is
`c8fb1ad9bed086ba4bb8fdb95130f6c87c9f5a8657c90edfdeff7a7629c2021e`.

#### Claim-funded native pool swaps

A holder can use a native CKB claim to buy tokens or a token claim to buy
native CKB. The pool and the claim vault verify the same reserve change.
The consumed backing equals the sold reserve increase. The claim retains
its original Lock and capacity through a partial debit or a full capacity
refund. For a native purchase, a separate owner-locked input covers exactly
the payout's occupied capacity, and the swap credits principal above that
floor. [Transaction coordinates](../../../examples/finance/claims/README.md#claim-funded-native-ckb-swaps)

| Signed CKB-VM settlement | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Exact native claim input | 3,162,985 | 2,950 | 385 |
| Exact token output | 3,119,155 | 2,849 | 385 |
| Exact token claim input | 3,242,089 | 3,279 | 401 |
| Exact native CKB output | 3,245,013 | 3,178 | 401 |

The archive `6f09b3a4d949813178ea8384f9347a8e53654c16e2841b02af55e2b7ff09b987`
replayed all 21 signed transactions in fresh CKB-VM contexts. The five
rejections cover incorrect backing or payout, recipient binding and the
holder's authority over payout storage. The accepted flow consumes both
claims completely, returns both claim Cells' capacity and leaves LP supply
unchanged.

The `native-pool` fixture on CKB `f7fa4436737756f97a24e254f22c13a36316ecea`
confirmed 22 transactions, including all four claim-funded swaps. The node's
dry runs and transaction-pool checks reported the same cycle counts.

| Committed CKB settlement | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Exact native claim input | 3,143,608 | 2,987 | 385 |
| Exact token output | 3,155,257 | 2,886 | 385 |
| Exact token claim input | 3,237,361 | 3,316 | 401 |
| Exact native CKB output | 3,243,473 | 3,215 | 401 |

The final live pool contains 51,355,104,034 shannons and 487,057 token units.
Both vaults have zero outstanding claims and the swap sequence preserves
the pool's 158,113,883 LP shares. All seven deployed CellScript ELFs passed
standalone verification with their source files. The node report SHA-256 is
`d1648bd70f929941c3df2a0cd6b1bf8c828c3ae20f74795367b0dd97fa1a66e5`.

### Concentrated price history

The concentrated history reader shares the constant-product replay of
committed blocks, transaction roots and one-to-one state succession. It
decodes the deployed fixed `PoolState` layout. Each observation binds the
pool Type, exact state Lock, revision, OutPoint, block, median time and tick
root. The query weights linear price after squaring the encoded square-root
price. It also weights signed tick and active liquidity. The host test
compares a two-segment active window with an independently calculated
weighted result. It checks a changed tip, bounded retention and a window
that includes time with zero active liquidity.

The 11-case private-node run observed both signed idle donations at height
114 and revision 1. A rollback to height 111 restored revision 0 in both
pools. The same signed bytes returned at height 115 and revision 1. For each
pool the SDK recovered the creation sample exactly and recorded a new block
and median time for the re-included successor. All four original and
replacement windows returned `NoLiquidity`. Querying the original
observations under the replacement tip returned `SnapshotChanged`.
The SHA-256 of `finance-node-report.json` was
`83d40345d7c7b9595a2cf08234ec9515b2f972c6e41d1fe0a870a2f43dbd326a`.

The constant-product regression passed all 40 cases on the pinned node
with the shared reader. Both eight-segment price windows agreed with the
independent reserve-price integral, and the observer rejected the original
snapshot under the replacement tip. Its `finance-pool-price-history.json`
had SHA-256
`5f7dd252d1a54e3b71c93383be21aa50bc37e70c829cfde32ada1aead72bb2de`.

The active-window run committed 44 transactions on private CKB
`f7fa4436737756f97a24e254f22c13a36316ecea`. At tip 532 it read the pool
through revision 7 and matched the live Cell and tick root. Six nonempty
intervals after the first funded range covered 126,069 ms of node median time.
Independent integration of the squared prices, signed ticks and active
liquidity matched the client quote of 4,327,578,080 in Q32, mean tick 37
and mean liquidity 6,174. A request one millisecond beyond the selected
freshness bound returned `Stale`. The report records the state OutPoint
and block for each interval. The SHA-256 of `finance-node-report.json`
was `cbe1bdc474d427914a96717ce4f0f10f87a45154ab4d63b735bca539ac5b2f87`.

### Historical price limits in concentrated wallet swaps

The wallet binds the history and swap quote to one confirmed tip, exact
pool, ordered assets, current OutPoint and tick root. A-for-B weights the
linear B-per-A price. B-for-A computes the reciprocal from each Q32
square-root price before integrating. The two directions therefore have
their own time-weighted prices. The arithmetic regression tests two
different priced intervals, then checks the rounded-up output floor and
rounded-down input cap. It also rejects a different tip, predecessor or
root and an expired window.

The SDK uses the actual quoted input for the exact-input floor, including
a trade that stops at a boundary before consuming the full offered
amount. The exact-output cap uses the exact requested credit. The builder
places the resulting bound in the existing `SwapReceipt` before signing.
The private node first uses the funded window for its B-for-A trade.
The return trade selects a recent window ending when the pool entered
the empty range, and uses the newer live predecessor for settlement.
The price reader rejects windows that include time without active
liquidity. The integration command recomputes the time integral from the
recorded samples and reads the mode, amount and bound from the signed
receipt using the generated fixed Cell layout.

Both receipt architectures commit a 26 B input and 23 A output with a
minimum of 20 A. The return trade commits a 5 A input and 4 B output with
a maximum of 5 A. The zero-discount wallet policy rejects both trades
before signing.

| Signed trade | Two receipt Types (cycles) | One receipt Type (cycles) | Two receipt Types (bytes) | One receipt Type (bytes) | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| B-for-A exact input | 2,579,186 | 2,601,514 | 4,218 | 4,181 | 1,323 |
| A-for-B exact output | 2,913,182 | 2,942,223 | 5,284 | 5,247 | 2,389 |

Both variants use the same wallet policy, existing Cell layout and
on-chain admission. This SDK delivery required no compiler, grammar,
ABI or package resolver changes.

The paired runs compared the signed bytes and node costs under each
receipt architecture. Developer replay covers six settlements in each
architecture, including both wallet swaps and all four Position fee
collections. Architect admission includes standalone production and
source verification of the seven two-receipt and six unified-receipt
ELFs. The integration check rejected a recorded average altered by one
Q32 unit.

| Receipt architecture | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Two receipt Types | `62cea69d1c744e0ae2f219f61e60fef70c316b5fee030f8a36219a6682fe53fc` | `1c39eb7868b3d97c92f8195c0de549b97bec3e07c58d8afafdf136e56e66a52b` |
| One receipt Type | `bd28ea5cac21c453114b37aedca7f19c78249e9b51d6e782b1bcb9379f2c3b82` | `2a21fb9e3cbacda9848be1a6e8ca1e2bb47b7e01a3009ba8515e9dedb087bf5e` |

The application applies its lookback, cadence, liquidity and discount
parameters at signing. The current SDK reader uses the node's canonical
median time for observations and accepts an explicit wallet clock.
The disposable-node fixture uses its own median clock under a bounded
5,000 ms lookback. The [on-chain observation page](#on-chain-concentrated-price-observation-pages)
uses the block timestamp of the observed state.
[Paired acceptance commands](../../../examples/ckb-sdk-builder/README.md#comparing-the-range-receipt-types)

### Persistent price history for long-lived pools

The constant-product and concentrated readers persist up to eight
checkpoints per deployment scope. The private writer key authenticates
the complete retained sample sequence and the median-time watermark at
the anchor. Scope binds the network, exact pool Type and state Lock,
creation coordinates and retention. The concentrated reader also binds
the canonical pool key and the generated state layout. The reader
checks the anchor against the canonical node and then checks the
committed transactions, revisions and coverage through the requested
tip. The node source reads packed blocks to retain the original header
while recomputing the transaction commitment.

The SDK keeps its 4,096-block default uncached entry. The store accepts
a caller-specified fetch budget, and a valid checkpoint uses that
budget only for the anchor and the following blocks. The long-history
regression resumes at block 4,098, reads three blocks, and matches the
full replay through block 4,100. It also rejects a changed saved
median time. A separate persistence regression reopens the writer and
rejects modified, foreign-scope, foreign-key, future and replaced
checkpoints.

The private-node fixtures reopen the store before quoting. The pool
rollback uses one block to validate the surviving anchor. Reinclusion
rejects the replaced checkpoint and recovers from that same surviving
anchor. Recovered observations and median coverage match a clean
replay. Both concentrated receipt architectures reuse the recovered
history for their signed wallet bounds. Their first wallet quote reads
58 blocks from the donation checkpoint and the next reads seven blocks
from the first wallet quote's checkpoint.

The constant-product Developer and Architect runs each recorded 40
cases, including 23 node commits. The price consumer traded 100 A for
437 B in both runs.
The signed transactions are byte-identical and both use 3,027,247 cycles.
The two median-time histories produced wallet floors of 389 and 394 B.
Each floor matched the integral over its own eight intervals, and both
windows exclude the end instant. The paired check replays the Developer
wallet ProtocolBundle and independently verifies ten Architect ELFs.

The concentrated runs recheck twelve Developer settlement bundles and
independently verify thirteen Architect ELFs across the two receipt
architectures. Each pair has the same signed bytes, fees, cycles and
confirmed settlements. Across architectures the wallet guards match,
with the same `[26, 23]` and `[5, 4]` settlements and the same receipt
limits.

| CKB 0.207.0 run | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Constant-product operations | `6d6decab8dba0687c29290fcb016c43de705a3dd51bc600722f04e3451273fcf` | `2c0fdae9b5c9f0631b2cc51f8d8b8243bae4e530831f5ea87b5fe7973983c694` |
| Concentrated, two receipt Types | `ef5a5a7d6eeb977a6924981afa4e5c5b8ded3766fb9c01758d80e9c8ecac2907` | `5e055e74d7de001463c0b3cba8448e0d3e6266610c248c99d425e35af54590a1` |
| Concentrated, one receipt Type | `cbc526dcf107ebfae0e367bcb0793a93697c994c5a7476cae8823a08e84e57b4` | `dc88478db6147cda989924db58f42bef97136810ed94449d5ff1b0e566cae4a9` |

The detailed constant-product history reports have SHA-256
`988ad08539943c527355835f8801426f83064150d2428f89c7a20122cc36da21`
and `fac7a652224b5bc2bd46c941536419cc095a939d2f6196aa886e51b5adf6f9ae`
in Developer and Architect respectively.

Price history recovery uses the existing Cell data and wallet rules.
This work required no compiler, grammar, ABI or package resolver
changes.
[SDK and cache scope](../../../examples/finance_client/README.md) · [Paired acceptance](../../../examples/ckb-sdk-builder/README.md#comparing-the-range-receipt-types)

### On-chain concentrated price observation pages

The optional [price observation page](../../../examples/finance/price-observation/README.md)
shares a transaction with the pool transition and retains the latest three
samples. Its Type binds the page origin and exact pool identity, including
the state Lock. Each append follows the prior observed revision. The
existing pool and reserve Scripts enforce the ordinary settlement rules
in the same transaction. A skipped transition prevents the existing page
from claiming continuous coverage across that revision.

Each sample reads the timestamp and block number of the actual consumed
pool Cell's creation header. The page accumulates Q32 B-per-A price, biased
tick index, liquidity and active milliseconds over elapsed intervals.
Same-timestamp observations add zero weight. The following nonempty
interval uses the newer state. Elapsed time with zero liquidity leaves
the active accumulators unchanged. The distinction lets a consumer
check full active coverage and keep its upper freshness policy separate
from the historical clock.

The corpus exposed two general compiler boundaries. The new
`creation_header_hash` projection reads and hashes the exact 208-byte
packed header of an Input, GroupInput or CellDep. A transaction supplies
the actual creation block among its HeaderDeps. The independent checker
validates the admitted runtime sources, exact syscall buffer, digest and
caller storage. A VM regression rejects a swapped valid HeaderDep with
the same DAO fields and a missing creation header.

The page also indexes a fixed array of records and passes the copied
record to an ordinary helper. The caller previously supplied its pointer
with a zero length. The checked caller now forwards the full copied
record extent. The fixed array layout carries samples through that call.
Both features use the current grammar and frozen package resolver.
The existing lock and frozen build commands bind the package closure.

The Developer build uses compiled assurance and a fail-closed policy
check. The Architect build adds independent production verification
against the same frozen sources. The paired regression requires zero
independent sidecars in Developer mode and checks the bindings, structure,
lowering and typed semantics for Architect mode. Both preserve the lock
and produce an identical 34,064-byte page ELF under CKB Data2 with CKB
data hash `c60da2f1d0743f35bf82a98a9e0fd8f3a6679c5d487b17b7c18dbcb9e62f3295`.

The signed CKB-VM regression executes four observations at relative times
0, 0, 11 and 17 ms in each receipt architecture. Both retain the same last
three samples and reach 17 active milliseconds. Both reject a substituted
HeaderDep, an altered integral and an append after an unobserved revision.

The initial co-spend private-node fixture ran against CKB 0.207.0 at
`f7fa443673775`. It mined ordinary node templates at a fixed one-second interval. Each
receipt architecture records four confirmed observations at relative
times 0, 3,000, 6,000 and 9,000 ms with page counts 1, 2, 3 and 3.
Both record the same normalized price, tick, liquidity and accumulated
active time. The paired check requires identical signed transactions,
fees, cycles and confirmed page data within each assurance pair.
Both modes commit a pool-only transition and execute the same three
rejections against the page Type without submitting the candidates.

| Receipt architecture | Developer frozen-source replays | Architect production-verified ELFs | Page transaction maximum cycles | Maximum serialized bytes |
| --- | ---: | ---: | ---: | ---: |
| Two receipt Types | 7 | 8 | 2,157,507 | 3,617 |
| One receipt Type | 7 | 7 | 2,159,822 | 3,580 |

Each page update pays 100,000,000 shannons and carries 261 witness bytes.
The split fixture carries one additional 37-byte code dependency. A
builder that selects the dependencies used by an individual donation
can omit the receipt code.
The SDK now retains the named artifact selector in the Developer source
recipe and derives its witness entry from compiler metadata. The SDK
lane uses the existing grammar and frozen package closure. In the
fixture, the page and optional funding code use a second deployment
transaction to fit the node's 512,000-byte transaction limit.
[Paired node reproduction](../../../examples/ckb-sdk-builder/README.md#authenticated-price-observation-pages)

#### Read-only price observation publication

The `read-only-page` artifact publishes an observation from a live pool
CellDep. It binds the resolved pool Type, state Lock and exact creation
header. Both page artifacts require the next revision and use the same
bounded sample layout and cumulative arithmetic. The read-only publisher
can publish before an ordinary pool transition. It spends only page and
publisher funding Cells. The co-spend artifact puts publication and the
pool transition in one transaction. A separate publisher pays for its
transaction and can lose the opportunity to observe when another
transaction consumes that pool revision first.

The compiler now exposes `ckb::cell_dep_data::<T>(index)` for immutable
local reads from a Cell-backed fixed layout of 1–512 bytes. The independent
checker binds the constructor and its index to the resolved dependency
coordinate, validates the source, full extent, status test and result
storage, and cross-checks the runtime access against its typed view.
Ordinary Input and Output data views retain their existing source checks.
The language uses the existing generic-call syntax and frozen resolver.

The signed CKB-VM comparison runs both publishers against each of the
same four pool predecessors at 0, 0, 11 and 17 ms. Each receipt
architecture records identical 416-byte Page data across the two
publication paths. Both publishers reject an unrelated creation header,
a changed cumulative price and a skipped pool revision. The read-only
publisher also rejects a repeated observation of a live revision. Its
successful publication leaves the predecessor live.

The pinned private-node comparison publishes both pages at four consecutive
revisions under each receipt architecture. The two publishers read the
same actual predecessors and produce the same Page data at 0, 6,000,
12,000 and 18,000 ms relative to the first sample. Each Developer and
Architect pair matches 15 signed commits and seven page rejections.
The audit replays 11 frozen Developer ProtocolBundles per receipt
architecture and verifies nine Architect ELFs for two receipt Types
and eight ELFs for one receipt Type.

| Receipt architecture | Co-spend maximum cycles and bytes | Read-only publication maximum cycles and bytes |
| --- | ---: | ---: |
| Two receipt Types | 2,162,247 cycles, 3,654 bytes | 1,770,026 cycles, 1,549 bytes |
| One receipt Type | 2,142,849 cycles, 3,617 bytes | 1,754,661 cycles, 1,512 bytes |

The co-spend measurement includes the pool donation. The read-only
measurement covers the separate publication transaction. Each measured
transaction pays 100,000,000 shannons. The read-only publisher leaves the
pool and reserves available as inputs to the next transaction.

With compiler cache generation v339, adding the read-only entry
changed the co-spend ELF from 34,064 to 33,680 bytes because the inliner
counted both callers of `with_interval`. The regression builds both
source closures with their own frozen locks and compares exact co-spend
ELF bytes. Generation v340 plans replay and checked-arithmetic fusion
from the selected callable closure. For tagged dispatch, the closure
includes every variant and common check. Full-module source validation
precedes replay, and physical Cell binding validation follows replay.
This compiler fix makes the publication comparison independent of
the additional entry's effect on the inlining budget. With the two
publishers present, the co-spend ELF again has 34,064 bytes and CKB
data hash `c60da2f1d0743f35bf82a98a9e0fd8f3a6679c5d487b17b7c18dbcb9e62f3295`.
The read-only ELF has 33,496 bytes and CKB data hash
`0ba5647fc41d3d154c4193d90e95093c4e9040d4caa4b98c7e0732a25904d622`.

Uncapped scoped replay moved an additional branch-heavy helper into
the Position entry and exceeded its existing 106,496-byte ELF ceiling.
The same frozen one-receipt deployment was built with each candidate
using compiled assurance and the fail-closed gate. The cap counts typed
replay steps at single-use sites, including nested replay.

| Replay policy | Position bytes | Swap receipt bytes | Pool bytes |
| --- | ---: | ---: | ---: |
| v339 module-wide | 100,568 | 230,864 | 127,608 |
| Scoped, uncapped | 106,824 | 241,552 | 127,608 |
| Scoped, 160 steps | 104,416 | 220,520 | 127,200 |
| Scoped, 192 steps | 99,376 | 220,520 | 127,200 |
| Scoped, 96 steps | 97,912 | 219,768 | 128,224 |

The 96-step candidate has the smallest combined size in this fixture.
It preserves the co-spend identity and keeps both the Position and Pool
under their existing per-ELF ceilings. The escrow ELF remains 30,272
bytes in all five builds. The cap is an internal compiler policy.
The finance sources, grammar and frozen package closure use the
same ABI and validation rules.

The smaller one-receipt Swap ELF exposed a separate verifier limit.
Its sparse v1 lowering record occupied 4,273,132 bytes, so checked
module projection rejected it under the 4,194,304-byte file ceiling.
The new sparse block encoding reduces it to 4,012,398 bytes.
The comparison holds the 219,768-byte ELF fixed and restores all
5,464 blocks field for field. The remaining lowering fields also
match exactly. The verifier keeps its existing byte and work ceilings.
[Verified artifact boundary](../../CELLSCRIPT_VERIFIED_ARTIFACT_BOUNDARY.md)

The v340 private-node run repeats the publisher and escrow transactions
with both receipt architectures. Maximum signed-node estimates and
serialized sizes are shown below. Both publisher paths retain the same
observations and the escrow uses the same 12,000 ms quote window.
Every mode records 21 commits and 15 rejected signed candidates per
architecture. The paired check matches all signed cases and ELF bytes,
replays 34 Developer ProtocolBundles from frozen source with no
independent sidecars and independently verifies 19 Architect ELFs
against their frozen sources.

| Receipt architecture | Co-spend cycles and bytes | Read-only cycles and bytes | Escrow release cycles and bytes | Refund cycles and bytes |
| --- | ---: | ---: | ---: | ---: |
| Two receipt Types | 2,145,699 / 3,691 | 1,752,929 / 1,586 | 1,756,392 / 1,442 | 1,668,685 / 1,304 |
| One receipt Type | 2,159,085 / 3,654 | 1,766,208 / 1,549 | 1,772,644 / 1,405 | 1,685,476 / 1,267 |

[Observation package](../../../examples/finance/price-observation/README.md)

#### External price-gated escrow

The escrow is a separate Type Script that releases native CKB to an
exact beneficiary Lock only after verifying the authenticated window.
The escrow's Type args commit to its 208-byte policy, including the
exact Page Type, pool Type and state Lock. The transaction spends one
escrow and pays out at its input's absolute index. This allocates
distinct payout slots across gates. The owner's ordinary Lock also
authorizes the spend. An alternative refund pays the original Lock
under the policy's canonical absolute-block `since`.

The release reads the live Page and live pool as CellDeps. It binds the
page head to its historical header and the pool to the header that
created that exact Cell. The requested market may be zero or one
revision ahead, with a configured historical-time lag. The consumer
uses the newest retained endpoint that reaches the minimum lookback
and checks consecutive revisions, per-interval cadence, full active
coverage, minimum mean liquidity and the price band. The SDK checks
the exact live OutPoints and canonical headers against a selected
tip. Its age limit compares the tip's observed raw timestamp with
the sample head. Both the history and live-pool bounds can still hold
during a quiet market. Current-tip freshness is a client observation
that must be rechecked as the tip changes.

The pinned CKB node pays 100,000,000,000 shannons per release through
each publisher. Both receipt architectures quote revisions 2 through
4 over 12,000 ms, with price 4,294,967,296 in Q32 B-per-A units,
biased tick 4,096, and mean active liquidity 7,000. The SDK rejects a
prior tip, a zero-age wallet policy and a two-revision pool gap. The
node rejects a wrong quote, an alternate Page Type, redirected capacity,
a stale market and a refund with the wrong `since` value. It then
confirms the refund of the same stale escrow.

Each mode and receipt architecture records 21 committed transactions and
15 rejected signed candidates. The default Developer run emits zero
independent sidecars and replays 17 ProtocolBundles from frozen source
per architecture. The explicit Architect run passes standalone production
and frozen-source verification for all ten ELFs in the two-Type deployment
and all nine in the one-Type deployment. The signed transactions and
ELFs match byte for byte within each assurance pair.

| Receipt architecture | Maximum release cycles | Release bytes | Refund cycles | Refund bytes |
| --- | ---: | ---: | ---: | ---: |
| Two receipt Types | 1,755,289 | 1,442 | 1,652,948 | 1,304 |
| One receipt Type | 1,757,073 | 1,405 | 1,712,203 | 1,267 |

Each release and refund uses a 433-byte witness and pays 100,000,000
shannons in fees. The consumer uses CellScript's existing packed
record witnesses, fixed CellDep layouts and input-`since` helpers,
with the current grammar and frozen package resolver.
[Escrow contract](../../../examples/finance/price-gated-escrow/README.md) · [Paired node reproduction](../../../examples/ckb-sdk-builder/README.md#authenticated-price-observation-pages)

### Private-node execution and recovery

The operations fixture ran 39 cases against pinned CKB source revision
`f7fa4436737756f97a24e254f22c13a36316ecea`. The original signed pool
transaction entered block 675. Rolling back to 672 restored the predecessor.
The same transaction entered a different block at height 676. The incremental
index and the clean replay both contained the same single live pool Cell.
The resulting `finance-cell-index-reorg.json` had SHA-256
`63b000b0ec280b7c0b1c90ca00935913649ece571743567e727fda0ef795366b`.
This run used the operations fixture without its frozen timing comparison.

The [restart fixture](../../../examples/ckb-sdk-builder/README.md#finance-cell-index-restart)
passed all 39 operations cases on the same CKB revision. Three observer
processes reopened the previous checkpoint at first inclusion, rollback
and reinclusion. The transaction entered blocks 675 and 676 on either side
of the rollback to 672. The final index and a clean replay agreed on six
live Cells and their creation blocks, covering one pool state, two reserves
and three LP Cells. The 45,000-byte checkpoint held 64 blocks of rollback
history. The `finance-cell-index-reorg.json` and checkpoint SHA-256 values
were `35d5e1de0b22e6c39c6d06e2fa6d60ba16f0648747e5d48ebd9e442136699d7a`
and `24852ffc2fb1c685a631d9227d7a14e8c1894007853d02519a3ec076f9ab64d8`.
The restart uses the existing SDK RPC and packed Cell interfaces. A fork
past the retained ancestor requires reconstruction from node data.

### Automatic Cell index recovery

Pool discovery now opens the saved scope from the expected genesis, exact
filters and rollback depth. The cache retains eight snapshots per scope.
A private writer key authenticates all matching Cells and undo records
before automatic recovery uses them. This preserves completeness across a
restart, including a Cell whose creation precedes the retained journal.
The key resides outside the cache directory. A fresh store reconstructs
the complete scope from node history. An older checkpoint or a clean
replay can replace a damaged snapshot or one whose journal cannot reach
the selected branch. The SDK checks the node tip again before returning
the observation and writing a new checkpoint.

The packed RPC reader preserves the original header while recalculating
the transaction commitment, including the witness root. The CKB JSON
convenience conversion can reconstruct fields derived from the body.
The packed decoder accepts the CKB block's optional extension field.
Tests reject a substituted body, a changed tip and a checksummed snapshot
with a matching pre-journal Cell removed. A reorg older than the newest
journal exercises both older-checkpoint and clean-replay fallbacks.
[CKB packed RPC implementation](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/rpc/src/module/chain.rs)

The node fixture follows the exact signed swap through first inclusion,
rollback and reinclusion in separate processes. It damages the newest
checkpoint after rollback, then verifies that automatic recovery from an
older checkpoint matches the newly replayed live set and creation blocks.
The same store supplies the constant-product pool and reserve states for
the signed single-model and mixed-model route fixtures. Their builders
bind and check the live inputs again before signing.
[Reproduction command](../../../examples/ckb-sdk-builder/README.md#finance-cell-index-restart)

The Developer and Architect operations fixtures recorded identical recovery
counts on CKB `f7fa4436`. First inclusion advanced from height 705 to 708.
Truncation restored height 705 using the retained journal. After the test
driver damaged the height-708 checkpoint, reinclusion advanced to height
709 from the older checkpoint. All six live Cells matched a clean replay,
including the three LP Cells and every creation coordinate.

| Operations stage | Blocks fetched in each assurance mode |
| --- | ---: |
| Initial replay from genesis | 706 |
| First inclusion from checkpoint | 3 |
| Rollback through the journal | 0 |
| Reinclusion after rejecting the damaged checkpoint | 4 |

The Developer and Architect reorg report SHA-256 digests are
`598e0d55ddb3cc115127213e3db30d20eecf57cde6bba155663fc898742713fa`
and `34278dea3e3be553fedf66fd186119ad00d9035b7d295abc05e5a8eefd9154c3`.

The pure constant-product split fixture resumed from height 662 and read
three blocks to rebuild the stale exact-output quote. It spent the
observed pool successor with the original input cap and output floor.
Both assurance modes matched signed bytes and node costs across the
operations and split-route runs. The Developer replay reproduced all
36 captured ProtocolBundles across the two fixtures. The standalone
verifier checked all 17 Architect ELFs with source verification.

Each mixed split deployment ran five route quotes in both assurance modes.
The split receipt deployment fetched 511 blocks on the cold quote and
the unified receipt deployment fetched 495. Each subsequent quote
fetched three blocks from the preceding checkpoint. Both deployments
retained the exact ELF hashes and signed transaction bytes from the
previous runs. The paired mixed-route gate matched authenticated settlement
on all five cases, replayed ten Developer bundles and independently
verified all 23 Architect ELFs with their sources.

| Receipt deployment | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Split | `cd159a4e863990838102c868ce0411d89aa8f0e2d3da4fe4a76b6dc6a5f0bec6` | `8fc874f2e8566976def30d1aa766bf1b2b37d2ba4d8bb56984d4ab1e98950928` |
| Unified | `4ceab55f39cbac7313a9d2f99d9f897cfb3fbc02eade0d61d8da5755afbad9e9` | `915b64d526f7520b80325c58b29201b26b37294033c01a5f920a9ee255f49139` |

This work changes SDK storage and RPC handling. It reuses the already
locked `ring` version for local checkpoint authentication. The compiler,
source grammar and CellScript package resolver need no new capability.

### Price history and wallet recovery

The price history fixture replayed 47 blocks from the confirmed creation at
height 630 to the replacement tip at height 676. It recovered nine states
with revisions 0 through 8. The rollback to height 672 restored revision 7.
Both price queries used eight nonempty intervals and matched a separate
reserve-price integral. The first query returned Q32 value `19707279251`
through height 675. The replacement query returned `19687357459` through
height 676. The queries use the observed median times for their own windows.
The SHA-256 of `finance-pool-price-history.json` for this run was
`ed8b5ef1e9748665a402fe8ddee0566d6606a6aa76f547d3b9562f62f7232a6f`.

The operations fixture ran 40 cases with the wallet consumer on the pinned
node. It obtained a Q32 price of `19671951484` over an 18,401 ms window ending
at the replacement tip at height 676. It applied a 1,500 basis-point discount
to the reference and rounded the minimum up to 390 output units for a 100-unit
input. The swap delivered 437 at height 679 after rechecking the wallet clock
and all six inputs. It used 3,003,900 cycles, 2,743 transaction bytes and 321
witness bytes. The consumer rejected
the orphaned block's snapshot, an aged window, a lagging tip, insufficient
history, a sampling gap, insufficient reserve depth and a quote below the
output floor. The pinned build's `finance-node-report.json` and
`finance-pool-price-history.json` had SHA-256 values
`c91c7084c0d09e45550e51b1155984aa9fc3f0310510ee5949da776baafbbeb1`
and `b89428fa953e1219bd3359ca3296d2038dd7ddf03cb48cfa2e56209031cd7eb7`.

The same-pair split fixture committed both amount modes on the pinned node.
Each transaction executed eight compiled policy groups, two built-in Type ID
groups and one wallet Lock group. Its outputs occupied 214,900,000,000
shannons and it paid a single 100,000,000-shannon network fee. Both measured
cycle counts matched signed dry-run and transaction-pool admission.

| Mode | Input spent | Output received | Best single-pool quote | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | --- | ---: | ---: | ---: |
| Exact input | 3,000 | 13,008 | 11,511 output | 4,376,183 | 4,164 | 517 |
| Exact output | 1,407 | 5,000 | 1,492 input | 4,376,180 | 4,164 | 517 |

The exact-output trade left 193 units of its 1,600 input ceiling unspent.
The SDK checked all actual wallet and reserve changes. The SHA-256 of the
split fixture's `finance-node-report.json` was
`5fb4e4c9b10720368e0921dd6e53145fd84d17ca3242a9693f9f02d5d54cadb1`.

The extended fixture executes both direct splits and both mixed-path splits
on the same pinned node. Each mixed-path transaction updates three pools,
runs twelve compiled policy groups, three built-in Type ID groups and one
wallet Lock group, and pays one network fee. The exact-input two-hop branch
transfers 2,318 intermediate units between reserves. The exact-output branch
transfers 1,467. The trader's 940,000 intermediate units remain untouched
and the issued supply remains 1,000,000 units. Each mixed-path transaction's
outputs occupy 305,100,000,000 shannons.

| Mixed split | Input spent | Output received | Best single-path quote | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | --- | ---: | ---: | ---: |
| Exact input | 2,500 | 7,387 | 6,936 output | 5,889,927 | 5,626 | 717 |
| Exact output | 2,150 | 5,000 | 2,241 input | 5,886,153 | 5,626 | 717 |

The exact-output trade leaves 250 units of the 2,400 input cap unspent.
The extended fixture's `finance-node-report.json` had SHA-256
`20891202e1ef01ef75e00f03cf2aa58c77c029464c9ae32d7f177e304a616ed7`.

The live requote fixture passed 21 cases and reproduced the four established
split amounts. At height 629 the original exact-output quote estimated 3,923
input units for 10,000 output units. A second wallet submitted a competing
swap. The input check reported the spent pool predecessor in the transaction
pool view while the quote tip was still unchanged. The builder discarded the
unsigned candidate, and the node later reported its hash as unknown. After
the competing transaction committed, the SDK rebuilt the quote at height 632
from the observed successor and its two reserves. The rebuilt transaction
checked all nine inputs immediately before signing and committed at height
635. It spent 4,120 units under the original 4,500 cap, delivered 10,000 and
left 380 units of the cap unspent. Signed execution and transaction-pool
admission both measured 4,386,701 cycles. The SHA-256 of
`finance-node-report.json` was
`9bce54927e81e3095cbc52d4e5dddb673712304b004336e2b1c0b590737e3cab`.

The fixed-fee lane passed 23 cases on the pinned CKB node. It committed 12
single-pool swaps across three fee tiers, two directions and both amount
modes. The independent oracle searches the reserve product inequality for
the limit amounts. Each trade reconciled the full gross input
in the reserve, the payout in the wallet, unchanged LP supply and the fixed
fee from the decoded pool state. The SDK rejected all six exact-output caps
one unit below the minimum. Each single-pool transaction used 2,706 bytes
and 321 witness bytes. The maximum measured execution cost was 3,019,900
cycles.

| Fee (bps) | A spent for the opening A-to-B trade | B received | Fee numerator over 10,000 |
| ---: | ---: | ---: | ---: |
| 0 | 334 | 1,616 | 0 |
| 30 | 334 | 1,611 | 10,020 |
| 1,000 | 334 | 1,459 | 334,000 |

The final split considered all three pools and spent 3,000 units through
the 0 and 30 basis-point pools, delivering 12,677 units. The best single
path for those observed reserves delivered 11,245. The unselected pool's
predecessor remained live. The split paid a single 100,000,000-shannon
transaction fee and used 4,357,535 cycles, 4,164 transaction bytes and 517
witness bytes. The `finance-node-report.json` SHA-256 was
`a7a4b4c132df56814319ba40db639615543f55fe622f10b0fc17a26ba190a4c4`.
The existing split lane also passed 21 cases and reproduced all five signed
split transactions byte-for-byte after the witness builder was shared. Its
report SHA-256 was `cde15918a84a18b6629f5918837ffc842509a5f2272330096ac6ea7e99dd8e65`.

The wallet-funded native settlement run committed nine transactions and
observed one explicit node rejection before submission. The following
transactions used the existing token Type and both owner Locks. All four
had 1,336 serialized bytes, 222 witness bytes and 40,600,000,000 occupied
output shannons. The trader paid the 100,000,000-shannon network fee.

| Mode and direction | Native shannons transferred | Token units transferred | Pool-admission cycles |
| --- | ---: | ---: | ---: |
| Exact input, CKB to token | 8,500,000,000 | 28,985 | 3,288,144 |
| Exact input, token to CKB | 3,222,615,133 | 10,000 | 3,324,133 |
| Exact output, CKB to token | 5,746,688,854 | 17,000 | 3,275,741 |
| Exact output, token to CKB | 4,000,000,000 | 11,540 | 3,323,756 |

With the first exact-output case, 2,253,311,146 shannons of the input cap
stayed in the trader's change. With the other exact-output case, 8,460
units of the token input cap stayed in the trader's token Cell. The
provider's reserve retained its 6,100,000,000-shannon storage deposit
through all four swaps. Expansion and contraction added and released
3,200,000,000 shannons respectively under the same Lock, preserving
57,024,073,721 tradable shannons. The node rejected a token output one
shannon below its occupied minimum. The native fixture's
`finance-node-report.json` had SHA-256
`fba21f14b12bc4ac36b7ed273ea3661f582d7af9493477d94669afa2741ff867`.

The atomic migration fixture used one signed transaction per migration.
Both transactions burned 2,000 source shares and paid a single
100,000,000-shannon fee. The wallet funded the deposit and any swap from
distinct existing inputs. It received an equal or greater net balance of
each token after accounting for those inputs.

| Migration | Gross A/B prefunding | Net A/B returned | Destination shares | Cycles | Transaction bytes | Witness bytes |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Reallocate across two pools | 894 / 4,472 | 0 / 2,684 | 1,264 | 4,783,096 | 5,457 | 605 |
| Rebalance through a third pool | 1,277 / 4,472 | 0 / 719 | 1,805 | 6,436,180 | 7,427 | 833 |

The SDK reconciled the exact successor reserves for each leg. The
three-pool test also signed a candidate with a destination credit one
share below the required mint. The real destination Lock rejected it
with assertion error 5 before submission. The valid candidate was then
included using the original live predecessors. The SHA-256 of the run's
`finance-node-report.json` was
`c6fd12fdce30cf945ac23b6eb1c375e5765fe9b8dada19d129fe66f4277db0b0`.

### Wallet deadlines for orders and signed intents

The wallet entry point accepts a cutoff in Unix milliseconds and checks
the caller's wallet clock before invoking the signer or submitting a
transaction. Equality at the cutoff rejects. A rebuilt candidate can
reuse the same policy value. The deadline lives at the client boundary.
Its value is independent of any HeaderDep and existing order, nonce and
signature contracts retain their existing interpretation.

The disposable node fixture exercises a complete escrow order fill and a
swap with each of the registered and detached authorizations. Both intent
paths use the same raw transaction and differ only at the authorization
witness. The fixture signs all three before the injected wallet cutoff,
advances the node and checks that the wallet refuses both signing and
sending at the cutoff. The same signed bytes still pass node admission
with their original genesis HeaderDep. An independent relay commits
the order fill and detached swap using those exact signed bytes. The
control distinguishes a client cutoff from on-chain revocation.
The fixture ceilings are 20,000,000 cycles, 10,000 serialized bytes
and 2,000 witness bytes per transaction.

| Candidate | Cycles at both admission checks | Serialized bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Registered swap authorization | 4,149,320 | 3,400 | 413 |
| Detached swap authorization | 7,791,454 | 3,400 | 413 |
| Order fill | 2,899,789 | 1,897 | 289 |

The paired check replays four Developer ProtocolBundles from frozen
source with zero independent sidecars and verifies 11 Architect ELFs
against their frozen sources. It also checks the pinned external
BIP340 CellDep against the actual deployment, binds both relay commits
to the signed before-cutoff candidates and matches the raw bytes of
the two authorization routes. The pool, Order Lock, witness ABI, source grammar and package
resolver use their current contracts.
[Paired node fixture](../../../examples/ckb-sdk-builder/README.md#wallet-deadlines-for-orders-and-signed-intents)

### Atomic exact-output Claim swaps

A bounded SDK plan binds each exact-output trade to six distinct live
predecessors: the Claim vault state and reserve, the holder's Claim Cell,
and the pool state and both reserve siblings. Two trades require distinct
pool identities and Claim Types. The two-leg fixture has different
holders, opposite sold assets and one fixed slot for each payout and
remaining Claim. The existing composed pool Lock verifies the exact
output and the per-leg maximum input. The existing Claim Type verifies
the debit, the actual payout owner and the residual Claim's identity,
amount and original Cell capacity. A valid authorization signs the
actual transaction outputs.

The sequential and atomic paths start from independently initialized
pools with the same balances per leg. Both use the same owner keys,
per-leg fees and spend caps. The node also launches each pool with its
initial shares and the permanently locked minimum in the same
transaction. The atomic comparison checks a second-leg cap failure and
a redirected residual Claim before signing and committing the valid
candidate through both owner Locks. The affected pools and vaults must
remain live after each rejected dry run.

The paired acceptance tool reads the actual signed Cell data and the
resolved predecessor inventory. It searches the bounded gross-input
range using integer forward pricing, compares the swap's exact payout
and residual Claim, and reconciles the vault, reserve Cells and LP
quantity. The compiler, grammar, witness ABI and package resolver use
the existing composed-swap and Claim implementations.

Both designs spend 202 and 187 units from the respective Claims and
deliver exact payouts of 301 and 276 units. The residual Claims are
398 and 413 units and each retains 100,000,000,000 shannons. The
successor pools have reserves of `(80,202, 119,699)` and
`(119,724, 80,187)`. Both preserve 97,979 LP units per pool.
The measured transactions pay fees from the same funding wallet.

| Settlement | Signed node cycles | Serialized bytes | Witness bytes | Fee in shannons |
| --- | ---: | ---: | ---: | ---: |
| Sequential A for B | 3,270,692 | 3,458 | 401 | 100,000,000 |
| Sequential B for A | 4,861,738 | 3,527 | 470 | 100,000,000 |
| Atomic two-owner trade | 6,819,643 | 6,301 | 786 | 100,000,000 |

The limits of 10,000,000 cycles, 12,288 serialized bytes and 2,048
witness bytes apply to every signed comparison transaction. Each mode
committed 24 transactions and rejected two signed candidates. The
four pool launches use a precommitted genesis seed and mint the first
shares in the same transaction that creates the live reserves. The
paired check replays 15 Developer ProtocolBundles from frozen source
with zero independent sidecars and independently verifies all nine
Architect ELFs. The second pool Lock rejects the insufficient trade
cap, and the second vault Type rejects the redirected refund.

[Node and paired assurance commands](../../../examples/ckb-sdk-builder/README.md#atomic-exact-output-claim-swaps)

### Mixed Claim and wallet settlement

The mixed batch combines two exact-output operations on distinct
constant-product pools. Alice funds an A-for-B trade by redeeming part
of her backed A Claim. Bob funds a B-for-A trade from his wallet. The
SDK binds both plans to twelve distinct OutPoints and checks each gross
debit against that owner's own funding and cap. Neither operation
depends on funds released by the other. [FIN-16](https://github.com/CellScript-Labs/CellScript/issues/66)

Alice's Claim Type checks the backing debit, exact payout and residual
Claim under her original Lock and Cell capacity. Bob's wallet-bound
pool entry checks his actual capacity and asset inputs, both successor
asset Cells and the capacity change. Both use the existing pool state,
reserve and asset contracts. The atomic transaction uses the same
deployed Scripts, owner keys, initial quantities, pool fees and trade
caps as the sequential pair. Its second pool entry is bound to its
actual transaction coordinates. One additional Alice capacity input
funds the fee and the new payout Cell. Bob's wallet capacity is
preserved in both designs.

The independently checked result comes from the signed transactions
and authenticated live predecessors. The tool searches the gross-input
domain under the declared caps, verifies each owner's output amount
and capacity, and reconciles backing, reserves and LP supply. The
atomic transaction makes both updates indivisible and uses one network
fee. The sequential path can commit the Claim trade before the wallet
trade. The comparison uses the existing witness encodings and package
resolver. The new composition and reconciliation are SDK and tooling
changes.

Alice redeems 202 A of the 600-unit Claim for 301 B. The successor
Claim retains 398 A of backing and 1,000 CKB of capacity. Bob spends
187 B for 276 A, closing with 301 A and 413 B. His three wallet Cells
retain their full capacities. The two successor pools have reserves of
`(80,202, 119,699)` and `(119,724, 80,187)`, with LP supply unchanged
at 97,979 units per pool.

| Settlement | Node cycles | Transaction bytes | Witness bytes | Fee in shannons |
| --- | ---: | ---: | ---: | ---: |
| Sequential Claim trade | 3,245,014 | 3,458 | 401 | 100,000,000 |
| Sequential wallet trade | 4,695,621 | 2,944 | 398 | 100,000,000 |
| Atomic mixed trade | 6,548,820 | 5,718 | 714 | 100,000,000 |

The pinned node committed 20 transactions in each assurance mode.
With the valid signatures regenerated, the wallet pool Lock rejected
an insufficient input cap and a redirected wallet output. The Claim
Type rejected a redirected residual Claim. All actual inputs remained
live after those dry runs. The two modes produced identical signed
transaction bytes and deployed ELF bytes. The paired tool reproduces
11 Developer bundles from frozen sources and independently verifies
all nine Architect ELFs. It also rejects a report with the same false
wallet credit added to both assurance summaries.

| Assurance | Node report SHA-256 |
| --- | --- |
| Developer | `bb9926a92d244018550af2e991ac46962952890607e38af4d46acd279ef5d6b2` |
| Architect | `20bd668099ea27a21c75a6d02c81706034fa17f3535b8131c387cb922bd11a5c` |

[Node and paired assurance commands](../../../examples/ckb-sdk-builder/README.md#mixed-claim-and-wallet-swaps)

### Mixed native Claim and wallet command plan

The bounded exact-output plan pairs a backed token Claim purchase of
10 CKB with a second wallet's purchase of 5,000 tokens. The pools are
distinct. The Claim holds 15,000 tokens and the holder caps the debit
at 12,000 tokens. The wallet caps its debit at 8 CKB. The Claim holder
funds the native payout's occupied capacity in a separate input and
retains the Claim residual at its original capacity. The wallet trade
spends only principal above occupied capacity. A separate sponsor pays
the network fee.

The native Claim occupies the existing fixed transaction prefix. The
wallet picks its own absolute coordinates and spends actual predecessor
Cells. Both routes execute the existing pool, reserve, asset and Claim
checks under the same deployment. The paired verifier reconstructs the
least affordable gross input from forward integer pricing, then checks
the signed command, each holder's settlement, physical reserves, vault
backing and the sponsor fee. The current compiler, grammar and package
contracts support these two compositions.

Both transaction layouts debit 10,235 tokens and leave a backed Claim of
4,765 tokens with its original 1,000 CKB of Cell capacity. The other trade
debits 506,570,216 shannons and leaves the wallet with 9,493,429,784 shannons
of spendable CKB and 5,025 tokens. Both pools preserve their 158,113,883 LP
units. Signed dry runs reject a wallet cap one shannon short and a residual
Claim redirected to the other signer.

| Settlement | Node cycles | Signed bytes | Witness bytes | Fee (shannons) |
| --- | ---: | ---: | ---: | ---: |
| Sequential Claim trade | 5,001,415 | 3,562 | 486 | 100,000,000 |
| Sequential wallet trade | 4,636,605 | 2,758 | 398 | 100,000,000 |
| Sequential total | 9,638,020 | 6,320 | 884 | 200,000,000 |
| Atomic | 8,223,849 | 5,636 | 799 | 100,000,000 |

Each transaction must fit 10,000,000 cycles, 12,288 signed bytes and
2,048 witness bytes. The two assurance modes each committed 21
transactions and rejected two signed variants on CKB revision
`f7fa4436737756f97a24e254f22c13a36316ecea`. The replay matched the two
archives, reproduced 11 frozen-source bundles, and independently verified
all seven deployment ELFs. The replay report SHA-256 is
`336d42c85d025f9b2993f98bfdabcedf7d7a624b456b449f89fa3d407bdf8573`.

[Run both assurance modes and compare the archives](../../../examples/ckb-sdk-builder/README.md#native-claim-and-wallet-swaps)

### Native Claim close and wallet sweeps

The closing variant funds the token Claim with the exact gross debit
for the native purchase. It settles both trades, pays the exact native
principal, depletes the Claim vault and returns the complete ticket
capacity to the original holder as an untyped Cell.

The sweep also consumes existing wallet fragments from both signers.
Each wallet plan selects one exact fungible asset Type and empty native
Cells under one Lock. Each plan admits up to eight live inputs, orders
their OutPoints canonically and rejects duplicates. The SDK puts the
token sum in an output funded at its occupied capacity and returns all
remaining capacity in a native change output to that owner. It checks
both output floors and compares the final transaction against the plan
before signing. The fixture exercises one native and two typed fragments
per owner. The trade payouts and Claim storage refund retain their
required Script coordinates. [CKB capacity rules](https://docs.nervos.org/docs/tech-explanation/capacity)

The comparison uses one atomic transaction or two staged trades followed
by a staged sweep. Each path uses the same opening inventories, owner
signatures, payout bounds, custody checks and fee sponsor. The archive
reconstructs the trades and both sweeps from signed predecessors and
successors. It checks zero remaining Claim backing, the untyped refund of
the ticket's original capacity, exact token conservation per owner,
the released native capacity and the sponsor's fees. The earlier
partial-Claim profile uses the same replay with its typed residual.

Both paths debit 10,235 Claim tokens for the 10 CKB payout and release
the ticket's original 1,000 CKB of capacity. Each owner's wallet sweep
returns 100 tokens and 1,878 CKB above the native change Cell's
occupied capacity. Each sweep releases 142 CKB formerly occupied by
the second token Cell.

| Settlement | Node cycles | Signed bytes | Witness bytes | Fee (shannons) |
| --- | ---: | ---: | ---: | ---: |
| Staged Claim trade | 5,010,434 | 3,461 | 486 | 100,000,000 |
| Staged wallet trade | 4,655,202 | 2,758 | 398 | 100,000,000 |
| Staged sweeps | 4,951,483 | 1,868 | 319 | 100,000,000 |
| Staged total | 14,617,119 | 8,087 | 1,203 | 300,000,000 |
| Atomic | 8,445,042 | 6,581 | 895 | 100,000,000 |

Both assurance modes committed 23 transactions on pinned CKB revision
`f7fa4436737756f97a24e254f22c13a36316ecea`. The node rejected a wallet
cap one shannon below the required debit and a redirected Claim refund.
The SDK rejected redirected sweep change before signing. The paired
checker replayed 12 frozen-source bundles and independently verified
seven deployed ELFs. The replay report SHA-256 is
`af850238d340eee43b5e94627adcd831be516e8c4d6385b36b9b78de4d41d660`.

[Run the closing and sweep comparison](../../../examples/ckb-sdk-builder/README.md#native-claim-close-and-wallet-sweeps)

### Native sweep recovery after a competing trade

The SDK records the unsigned atomic transaction at a confirmed tip.
An independently funded 25 CKB purchase consumes the wallet pool's
state and both reserve Cells. A matching trade updates the staged wallet
pool. The client observes the stale tip and confirms that the three
original Cells have been spent. It rebuilds the quote against the new
pool state before calling any signer on the approved draft.

The rebuild preserves the Claim close and exact 10 CKB payout, both
recipients, the original wallet funding and sweep Cells, the sweep
outputs and the exact sponsor input. The wallet still buys 5,000 tokens
at an 8 CKB cap. A replay of the authorization with a cap set to the
original debit fails after repricing. The SDK checks that the final draft
matches the approved bytes and verifies freshness again before signing.

The staged and atomic alternatives use the same post-trade reserves,
amounts, owner authorization, custody checks and fee per transaction.
The archive derives each wallet debit independently, binds the three
old and three new OutPoints to the signed competing trade, and checks
that the retired transaction carries no owner signatures and never
appears in the committed history.

The wallet debit rises from 506,570,216 to 558,694,624 shannons. The
original 800,000,000-shannon cap still covers the purchase. Both paths
produce the same payouts, Claim refund and sweep outputs.

| Settlement after pool replacement | Node cycles | Signed bytes | Witness bytes | Fee (shannons) |
| --- | ---: | ---: | ---: | ---: |
| Staged Claim trade | 4,999,966 | 3,461 | 486 | 100,000,000 |
| Staged wallet trade | 4,675,803 | 2,758 | 398 | 100,000,000 |
| Staged sweeps | 4,929,494 | 1,868 | 319 | 100,000,000 |
| Staged total | 14,605,263 | 8,087 | 1,203 | 300,000,000 |
| Atomic | 8,431,549 | 6,581 | 895 | 100,000,000 |

These costs cover settlement after the competing trades. Atomic settlement
uses one sponsored fee and commits both trades and sweeps together. The
existing compiler, grammar and package model support the recovery path.

Both assurance modes committed 26 transactions on pinned CKB revision
`f7fa4436737756f97a24e254f22c13a36316ecea`. Both rejected a signed
wallet cap one shannon short and a redirected Claim refund. Archive
checks also rejected a substituted sponsor input in the retired quote
and a fabricated opening debit. The paired checker replayed 14
frozen-source bundles and independently verified seven deployed ELFs.
The replay report SHA-256 is
`f1f10ab35af04216a4788b1f19ac1f3e595961c281d0a6a48a7cb1950a700590`.

[Run the paired recovery comparison](../../../examples/ckb-sdk-builder/README.md#recover-a-native-sweep-after-a-competing-trade)

### Atomic Claim-funded concentrated settlement

Two holders spend backed Claims against distinct concentrated pools in
one signed transaction. Their vaults and asset Types are distinct.
Each leg binds its own six input OutPoints and settles under the
holder's standard CKB signing Lock. Each order crosses an initialized
tick into an adjacent funded range. A third signer supplies new output
capacity and pays the transaction fee.

The Claim Type verifies actual backing and reserve movement, the bought
asset delivered to the signing holder, and the holder's residual Claim or
capacity refund. The concentrated receipt pins the exact Claim verifier
ELF and binds its debit to the gross input calculated by the authenticated
tick replay. The pool Type pins that receipt and verifies the reserve
successors, price, principal, LP fees and tick root. The code hashes are
resolved in dependency order from the common asset and Locks through
the Claim and receipt to the pool Type. The direct constant-product and
native Claim paths keep their original entry and approval rules.

The SDK constructs both orders from live Cell data and the authenticated
tick index. Its input validation checks for repeated OutPoints and
charges the realised amount against each Claim and its backing. The paired
tool independently reconciles the signed vault, reserve and purchase Cells,
checks that both signing Locks and signature witnesses are present in the
node-admitted transaction, and matches the paid amounts and successor roots across assurance modes.

The combined code and wallet bootstrap exceeded the configured node's
597,000-byte block limit. Even after separating the Claim code, the remaining
group exceeded the 512,000-byte transaction pool limit. The fixture deploys
the Claim and receipt in a second transaction. The two swaps still settle
atomically. This change concerns deployment transaction packing. The compiler,
grammar, witness ABI and package resolver needed no changes. The isolated VM
test snapshot now stages the existing `finance_math` dependency alongside
the finance packages.

Both exact-input orders spent 58 of their 100-unit caps, paid out 52
units of the bought asset and left 542 units in each residual Claim and
vault reserve. The crossed ticks were 4,036 and 4,156. The SDK regression
exercises both exact-output receipt modes and rejects duplicated inputs
and insufficient backing. The paired node fixture exercises both
exact-input directions.

The pinned node committed 17 transactions in each assurance mode. The
second Claim Type rejected a redirected payout with exit 47, and all
13 inputs remained live before the valid batch was submitted. Both
modes admitted the same signed 11,931-byte batch with 5,183 witness
bytes and 9,087,265 cycles. The fee was 100,000,000 shannons. The two
bootstrap transactions were 366,542 and 273,800 bytes. The paired check
replays 11 Developer ProtocolBundles from frozen sources and independently
verifies all eight Architect ELFs. A paired report with the same
incorrect payout in both summaries fails signed reconciliation.

| Assurance | Node report SHA-256 |
| --- | --- |
| Developer | `945d9d9a1960c1363ab79b034fe84788c6fe6335f4fa110ec9c5838ab6658c79` |
| Architect | `1e75bdd18e0ce80de5c5cc8239eda698bc9674bc700fd3bbfc68019a6f29f7dd` |

[Node and paired assurance commands](../../../examples/ckb-sdk-builder/README.md#atomic-claim-funded-concentrated-swaps)

### Signed same-pool liquidity migration

The fixed-fee pool authenticates the original state, its two sibling
reserve out points, and the owner's LP input. It calculates the
withdrawal, optional rebalance, and redeposit on the same logical
balances and creates one real successor. The LP Type continues to
check the net supply delta. The pool checks the gross burn and mint
and the exact token and share refunds. The two reserves and the
continuing LP Cell retain their capacity.

The wallet signature covers the actual change Cell, which commits to
the plan witness hash. This binds the selected branch even though the
pool witness belongs to a different Lock group. A skip is explicitly
encoded with zero swap amounts, and a selected swap must meet its
minimum or fail the transaction. The owner pays the fee and new output
storage from one native input. This path uses the original LP principal
as the only source of token funding. The implementation uses existing
bounded witness views and deployment resolution.

The pinned CKB 0.207.0 node confirmed three same-pool migrations without
token prefunding. Each burned 2,000 shares, paid a 100,000,000-shannon fee
and used 3,080 transaction bytes and 425 witness bytes.

| Rebalance branch | Shares minted | A/B returned | Cycles |
| --- | ---: | --- | ---: |
| A to B, rebuilt against the current pool | 1,517 | 0 / 2,130 | 3,200,966 |
| Skip | 1,999 | 0 / 1 | 3,179,443 |
| B to A | 1,702 | 269 / 0 | 3,194,398 |

The run also confirmed the existing two- and three-pool migrations.
Across the lane, the node committed 18 transactions, rejected six invalid
candidates and rejected one stale submission. The wallet preserved the
original plan bytes and signed a new transaction after the competing swap.
The deployed CellScript ELFs passed standalone production-mode source
verification. The node report SHA-256 is
`e35103fb22d98234dda6c1c933491326436947d5756ceae38e933040ca35a2eb`.
[Transaction layout and signed plan](../../../examples/finance/README.md#same-pool-liquidity-migration)

### Signed migration with a destination-pool rebalance

The SDK quotes the withdrawal against one live pool and the exact-input
swap and deposit against a second live pool. The resulting transaction
spends two state Cells and four reserves, one holder LP Cell and one
native funding Cell. Each pool has a single real successor. The target
pair runs in reverse asset order, and the SDK attributes every refund
to its exact Type hash. The historical prefunded path and the same-pool
path still run in the fixture.

The two Lock groups execute identical compiled code and carry the same
generated entry bytes. The holder change binds the single ordered proof.
The source checks authenticated withdrawal proceeds and exact share
burn. The destination applies the signed swap or skip before computing
the deposit and the token refunds. The fixture checks mismatched entries,
a proof change under an intact wallet signature, a selected swap that
fails its minimum, and underpaid destination shares. It also commits a
competing swap at the destination, rejects the stale transaction, and
rebuilds with the same proof and fresh authorization. Each final candidate
pays 100,000,000 shannons.

| Target branch | Source shares burned | Destination shares minted | Token refund in target order (B / A) | Cycles | Transaction bytes |
| --- | ---: | ---: | --- | ---: | ---: |
| B to A after rebuilding | 2,000 | 2,396 | 1,369 / 0 | 4,859,623 | 4,844 |
| Explicit skip | 2,000 | 709 | 3,908 / 0 | 4,865,320 | 4,844 |
| A to B with full source exit | 17,360 | 5,739 | 34,589 / 0 | 4,838,125 | 4,679 |

All three use 645 witness bytes. The final transaction returns the full
capacity of the spent LP Cell and leaves the source's original 1,000
locked minimum shares. The SDK reconciles both live reserve pairs,
each pool's LP Type supply and both issued token supplies. The independent
signed CKB-VM test also settles withdrawal, swap and deposit as three
separate transactions and reconciles the same ordered quote.

The paired CKB 0.207.0 runs used the same genesis, compiler and SDK.
Both assurance modes produced the same seven CellScript ELFs. Across
the entire migration lane, 26 committed transactions matched byte for
byte, along with cycle counts, fee, ten verifier rejections and two
stale-input rejections. The Developer run emitted zero sidecars.
Architect emitted 14 sidecars and each ELF passed standalone production
verification against its frozen sources. Its pool ELF is 167,400 bytes.
The Developer and Architect node reports have SHA-256 digests
`172cdd7fb0bcab4ec21c8f2edd75a87e10192ca5f2b905767c28ee46e586acd9`
and `63bac5233f0f50463aa5fe13fc0da1a5e0ed6411d0bffce40772b5e17eed5697`
respectively.

The first node run exposed an ABI defect that also reproduced in the
standalone debugger against the destination Lock. The fixed-field
emitter copied 48 bytes of nested balances into local storage. The frame
pass failed to carry that extent into a helper call, so the callee
received a zero length and rejected with error 4. The compiler now
derives the extent from the actual fixed projection layout and the
allocated destination buffer. Direct and forwarded projections pass
the ordinary helper ABI under optimized and unoptimized code
generation. Borrowed and dynamically sized arguments retain their
existing checked length sources. The migration retains its typed
balance record and the same settlement rules. The resolver and source
grammar were sufficient for the transaction.
[Transaction layout](../../../examples/finance/README.md#migration-with-a-destination-pool-rebalance)

### Authorized migration between deployed pool policies

A pool deployment can select an export-only Lock entry and a separate
deployment can select an import-only entry. Both use the ordinary
fixed-fee settlement checks and the same migration arithmetic. The
measured source charges 31 basis points. The destination charges 45
basis points and uses the reverse asset order.

The deployment reserves a funding input to derive one CKB Type ID at a
known output coordinate. That gives both entries an immutable authority
identity before the two executable hashes exist. After both pools are
initialized, the deployment publishes the 168-byte policy under that
exact Type ID and an always-rejecting Lock. The record binds the genesis
domain, both exact pool Type hashes, and both distinct Lock code hashes.
The signed candidate resolves it through an indexed CellDep. Each pool
Lock authenticates its own predecessor, reserves and successor and applies
its side of the same ordered plan. The holder signature covers the raw
transaction with a change output committing to the generated witness.
Ordinary deployed pools retain their existing entry.

The node rejects a spend of the policy Cell, an omitted CellDep, an
out-of-range dependency selector, a byte-identical policy at another
Type ID, a source lacking the export entry, and an unapproved destination
deployed with the exact same import ELF. A competing destination swap
invalidates the original transaction. The rebuilt transaction keeps the
plan and authority and carries a fresh holder signature. Both successful
candidates reconcile the reserves, LP supply and total issued supply of
both assets. They use no prefunded token inputs.

| Authorized settlement | Source shares burned | Destination shares minted | Token refund in target order (B / A) | Cycles | Transaction bytes |
| --- | ---: | ---: | --- | ---: | ---: |
| B to A after rebuilding | 2,000 | 2,393 | 1,371 / 0 | 4,944,762 | 4,963 |
| Explicit skip with full exit | 19,360 | 6,871 | 37,834 / 0 | 4,891,354 | 4,798 |

Both candidates use 653 witness bytes and pay 100,000,000 shannons. The
full exit refunds the spent LP Cell's full capacity and preserves the
source's original 1,000 locked minimum shares.

The matched Developer and Architect runs built the same nine ELFs and
committed 17 identical signed transactions. They produced the same six
script rejections and one stale-input rejection. Developer emitted zero
independent sidecars. Its captured authorized swap replays through
`cellc protocol bundle check --artifact-assurance compiled` with admission
digest `a8eb764beaaa47dd7a0552898d090e9c783fb3dd8640bf2bb2b29e7588f8e852`.
Architect independently admitted each authored group and emitted 18
sidecars totaling 16,190,783 bytes. All nine ELFs passed standalone
production verification against the frozen sources. Both the export
and import ELFs are 160,176 bytes. The Developer report SHA-256 is
`a48e11b1c2ba2d03a49502b4065972182df2d2e68b618b34d8d188009074bc96`.
The Architect report SHA-256 is
`0137950ae2aaa4bd7a29b151091c2d33fef297593caca0e471643a5296eba936`.

The authority is an explicit deployment decision. Entry-specific code
pins the policy Type ID and the policy then pins the two executable
hashes. A commitment with both code hashes embedded in both executables
would create a circular identity. This deployment uses the existing
frozen resolver, data-hash execution, fixed-size entry arguments and
typed CellDep views. The implementation needed no compiler, grammar
or package manager change. The SDK shares one BIP340 signing implementation
across delegated Claim and Position mandates.
[Ordinary packages and policy layout](../../../examples/finance/README.md#authorized-migration-between-deployed-pool-policies) · [Pinned-node fixture](../../../examples/ckb-sdk-builder/README.md#authorized-pool-policy-migration)

### Concentrated Position migration command and permit

The SDK takes exact source and destination pool and Position identities
with complete tick indexes. It quotes withdrawal, an optional
destination rebalance and redeposit with proceeds only. The two pool
revisions advance once each. The quote carries separate funding proofs
and retains fees and fractional carry on the source Position even after
all its liquidity is removed. A competing target swap changes the
destination predecessor and quote while the original command bytes and
source transition stay identical. A selected swap that fails its signed
limit rejects the quote.

The 352-byte command binds the genesis domain, the two pool Types, the
two Position Types, the owner, the permit Type ID and the limits. The
companion 168-byte permit binds the ordered deployment pair and exact
Positions. A fixture publishes matching permit data twice under
different native Type IDs. The consumer pins its expected genesis,
Type ID and immutable Lock code. The CKB-VM accepts the expected
permit and rejects its byte-identical counterpart at another Type ID,
a missing permit, a changed destination Position and a changed
genesis. Spending the permit itself fails under its Lock.

Developer and Architect compile the same command and permit ELFs. The
fixture compares generated witness bytes, exact permit-candidate bytes,
validation results and successful CKB-VM cycles. The quote and permit
use the existing compiler, fixed-record ABI, CellDep readers and frozen
package resolver. The atomic skip branch below consumes those proofs through
the two pool and Position Types.
[Command, permit and focused tests](../../../examples/finance/concentrated-position-migration/README.md)

### Signed atomic concentrated migration without a swap

Two distinct Position executables select the export and import roles
and pin the native Type ID authorizing their migration. Each live pool
pins its corresponding Position executable and authenticates the
reserve successors and its own pair of tick updates. Both Position
Types authenticate their shared owner, permit and command and verify
their local funding leg. The owner signature covers the command hash
in the raw transaction. A typed command in each witness can therefore
be checked against one compact change output. The full plan need only
be retained in the witnesses.

The fixture signs real asset issuance, both pool origins, both opening
ranges, and the permit publication. It removes source liquidity and
increases the target range with its proceeds. All intermediate asset
flows are accounted for within the transaction. The final refunds,
network fee and capacity debit satisfy the same command in both
Position groups. The remaining source fee debt and fractional carry
survive the complete withdrawal of liquidity. A competing target
update changes the predecessor and requires a fresh transaction
signature with the original command.

| Signed CKB-VM settlement | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Partial migration after target update | 4,274,255 | 8,495 | 3,469 |
| Full source liquidity exit | 4,130,428 | 8,495 | 3,469 |

Both settlements spend no token funding input and each pays
100,000,000 shannons. The source retains fee claims of 60 and 30
units and their fractional carry after the full exit. The fixture
rejects eight candidates covering the missing and lookalike permits,
redirected refunds, an invalidated owner signature, a mismatched
command commitment, an ordinary import witness and excess fees or
capacity debit. Both assurance builds produce byte-identical export,
import and pool ELFs and the same generated entry payloads. The
ordinary Position lifecycle regression also passes.

The implementation exposed a general entry ABI defect. The runtime
passed the parsed length of an ordinary fixed record, while the
independent hash-borrow proof understood only the compact positional
profile. The compiler now emits the exact-length guard before
passing a fixed-record witness to the entry. The checker verifies
that guard, its failure edge, and the pointer and length at the
actual call. The versioned witness layout and external policy
profiles are unchanged. Cache generation v336 rebuilds the affected
ELFs. Canonical and malformed lengths are tested in both assurance
modes. The ordinary lifecycle uses a zero-filled command slot in this
new deployment's witness. A compact branch-specific witness ABI for
transaction-absolute Type entries would remove those bytes while
retaining the same named command and permit.

The node fixture covers this skip branch with confirmed tick histories,
native Type ID publication, live CellDep resolution and standard SDK
signatures. The shared code and the two policy pairs deploy in three
transactions. CKB rejected the combined 840,290-byte deployment against
its 597,000-byte block limit. This changes how the code is published. The
migration itself still executes both funding legs atomically under the
same policy checks.

| Pinned CKB node settlement | Cycles | Transaction bytes | Witness bytes | Fee (shannons) |
| --- | ---: | ---: | ---: | ---: |
| Partial migration after target update | 4,246,516 | 8,532 | 3,469 | 100,000,000 |
| Full source liquidity exit | 4,109,043 | 8,532 | 3,469 | 100,000,000 |

Each node run committed 16 transactions, rejected four invalid candidates
and rejected the original signed candidate after its destination
predecessor was spent. The invalid cases cover a missing permit, a
byte-identical permit with a different Type ID, a redirected refund and
a fee above the signed limit. The same command survives the stale-state
rebuild with a fresh holder signature. Both runs match in ELF bytes,
signed transaction bytes, fees, cycles and negative outcomes.

Each migration binds 12 authored Script groups to seven distinct ELFs.
The Developer run replays the partial migration with 12 frozen-source
admissions and the same ProtocolBundle digest. The Architect run verifies
all 12 group admissions independently. All ten deployed ELFs also pass
`cellc verify-artifact --production --verify-sources` against the
Architect run's frozen sources. The existing unified range lane
committed 43 transactions with the shared deployment builder.

The node lane required no grammar or package-resolution changes.

[Transaction layout and reproduction](../../../examples/finance/concentrated-position-migration/README.md#atomic-withdrawal-and-redeposit)

### Selected destination swap in a concentrated Position migration

The destination receipt verifies the ordered swap and funding proof.
Both architectures use the source withdrawal to fund the swap and deposit.
The Position entries bind the receipt terms to the existing holder
command and immutable permit. The target receipt verifies execution,
fee growth, the post-swap tick commitment and the deposit independently
of the SDK quote. Both paths enforce the same refund, transaction fee,
capacity debit and Position ownership rules.

| Pinned-node settlement | Split cycles | Single-receipt cycles | Split bytes | Single-receipt bytes |
| --- | ---: | ---: | ---: | ---: |
| Rebuilt partial migration, A-to-B exact input | 4,989,081 | 4,892,033 | 10,810 | 10,423 |
| Full source exit, B-to-A exact output | 4,833,497 | 4,751,314 | 10,810 | 10,423 |

Both architectures pay 100,000,000 shannons in each settlement. The
gross inputs and outputs are 5 and 3 in the first settlement and 4 and
3 in the second. The holder receives asset refunds of 13 and 22 after
the partial migration and 52 and 46 after full exit. The source retains
its 60 and 30 fee units and the same fractional carry. The successful
settlements use 5,063 witness bytes with two receipts and 5,019 with one.

Both architectures passed the paired Developer and Architect node runs.
Each run committed 16 transactions, rejected four invalid candidates,
and rejected the original stale signed transaction. Within each
architecture, ELF bytes, signed transaction bytes, fees and cycles
matched exactly. The Developer emitted zero independent sidecars and
the captured partial migration replayed to its frozen-source digest.
The Architect independently admitted all 14 authored groups for each
split migration and all 13 groups for each single-receipt migration.
All 19 deployed ELFs passed standalone production verification against
their frozen sources.

The signed CKB-VM fixture also accepts both directions in both amount
modes with the same predecessor balances. It rejects a different but
still achievable payout floor, invented source proceeds, a changed
post-swap state, an invalid funding proof, redirected refunds and
a deposit above the command maximum. The split path also rejects a
missing funding receipt. Each path commits a partial migration and
a complete source exit. The four accepted candidates took
4,944,188–4,999,105 cycles with split receipts and
4,852,575–4,897,948 with one receipt.

The single receipt removes one output and one Type group. It saves
36,424 bytes across the deployed receipt ELFs and 387 serialized bytes
per settlement. Its individual lowering record is 4,179,932 bytes,
14,372 bytes below the default standalone checker budget. The larger
individual record makes further sharing of repeated evidence a compiler
and checker optimization worth measuring.
[Layout and test command](../../../examples/finance/concentrated-position-migration/README.md#selected-destination-swap)

### Compiler repairs for the selected destination swap

The migration's signed command and receipt checks exposed a host-stack
overflow in generic specialization followed by a second overflow in
expression type checking. The generic pass now uses a work list for
binary trees, and the type checker iterates over the left-associated
operator spine. Evaluation order and short-circuit state merging use
the existing rules. A 255-operator condition with 128 generic calls
compiles with the default Rust test stack, and an ill-typed rightmost
operand is rejected through the usual type error.

The pool's dependency closure also exceeded the callable limit in its
nominal declaration catalog. When the optional callable inventory
overflows, the producer can omit private dependency helpers while
retaining importable signatures, the root declarations and the
nominal owner bindings. The executable helper evidence still comes
from checked IR. The independent checker applies its existing catalog
bounds and owner checks. A package regression exercises aliases of one
nominal type through a dependency with 128 private helpers and 128
unselected entries.

The four-artifact business anchor had a stale ProtocolBundle digest.
The refreshed fixture passes with its recorded transaction bytes,
artifact identities and execution measurements.
The selected migration required no grammar or package-resolution changes.

### Temporal node observations

The temporal fixture funded ordinary wallet Cells at block 47. It
submitted each payment on its first observed pool admission and checked
the resulting inclusion against its decoded lower bound. Pool admission
is recorded at the current node tip. Block inclusion has its own height.

| Input domain | Last immature tip | First admitted tip | Included at |
| --- | ---: | ---: | ---: |
| Absolute block | 55 | 56 | 59 |
| Relative block | 55 | 56 | 59 |
| Absolute epoch | 58 | 59 | 62 |
| Relative epoch | 58 | 59 | 62 |
| Absolute timestamp | 100 | 101 | 104 |
| Relative timestamp | 102 | 103 | 106 |

The SDK and node rejected a reserved flag. A separate signed self-payment
referencing the header at block 47 remained admissible after the local
wallet cutoff and was included at block 109. Each of the six time-locked
payments was 425 bytes with 85 witness bytes. Peak admitted execution was
1,659,285 cycles. The SHA-256 of the temporal run's `finance-node-report.json`
was `3a197e47ecab06baeb3e8c2048405164cc13fa59d275032a8071e012cd9ce327`.
The amounts and planned heights are fixture observations. The chain
contract comes from [CKB RFC 0017](https://github.com/nervosnetwork/rfcs/blob/master/rfcs/0017-tx-valid-since/0017-tx-valid-since.md).

The LP portfolio fixture transferred 2,400 shares at height 596. Rolling
back to height 593 restored all 21,360 circulating shares to the original
holder. The identical transfer reappeared at height 597. The recipient's
increase and merge left 4,636 shares under its Lock. Partial redemption
left 3,636 shares and the final redemption removed the holding. The first
holder retained 18,960 shares and the permanently locked minimum remained
1,000 at every observation. The final wallet portfolios matched a clean
replay, including each holding's OutPoint and creation block. Among the
six committed lifecycle transactions, the increase used the most
resources at 3,100,944 cycles, 3,008 transaction bytes and 341 witness
bytes. The run's
`finance-node-report.json` had SHA-256
`27295add7d73c61b7fa4bbf72039de18e1ce832a17dd2d93d68d0137347bfe48`.

### Time, price history and Position recovery

CKB evaluates the six input `since` domains as lower bounds in the
candidate's chain context. Each of block height, epoch fraction and
timestamp has absolute and relative forms. Timestamp maturity uses the
inclusion parent's median time. Before RFC 0028 activation, the relative
timestamp counts from the median time of the input's creation block's
parent. After activation it counts from the creation block's timestamp.
A `HeaderDep` identifies a specific referenced header. In the temporal run an unchanged
historical header accompanies a transaction that the node accepts and
includes after the local cutoff. An on-chain upper expiry would require
additional agreed freshness evidence.
[Temporal fixture](#temporal-node-observations) · [Pinned CKB verifier](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/verification/src/transaction_verifier.rs)

The wallet refuses to sign or submit at or after its cutoff. The order
and swap intent controls establish the boundary by observing node
admission of the exact signed bytes after the cutoff. A separate relay
commits the already signed order and detached intent on the fixture chain.
[Wallet deadline evidence](#wallet-deadlines-for-orders-and-signed-intents)

The price reader returns distinct outcomes for an uncovered window,
missing retained history, excess sample gap, stale coverage and zero
active liquidity. Staleness uses the caller's current time and maximum
coverage age. A node fixture checks coverage one millisecond beyond that
bound. Quotes use a specific tip, so an earlier branch's observations
return `SnapshotChanged` when queried against a replacement tip. Both
pool readers recover through the surviving checkpoint and match cold
replay. Re-included transactions preserve their signed bytes and outputs
and take their observation block and median time from the new branch.
[Host price model](../../../tests/finance_price_history.rs) · [Concentrated price history](#concentrated-price-history) · [Persistent readers](#persistent-price-history-for-long-lived-pools)

Position subscriptions deliver best-effort snapshots at application-selected
tips. Several transitions between polls can collapse into one observed
change. Each batch reports the previous tip, new tip and common ancestor.
A failed poll preserves the last successful snapshot, and loss of the
retained ancestor requires a fresh replay. Registration and delivery
state live in the application process. Re-registration after restart
produces a fresh initial snapshot.
[Subscription interface](../../../examples/finance_client/README.md#subscribe-to-concentrated-positions)

The two-Position node fixture closes one Position, rolls back the closure
and verifies the restored Cell byte for byte. The shared observer and two
individual watchers compare full Cell records at each tip. The rollback
notifies both subscribers in ID order, while closure and re-inclusion
notify only the subscriber whose Position is spent. The re-inclusion
uses the original signed transaction and the same capacity refund OutPoint
in a different block.
[Node fixture](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

Both assurance modes observed the same closure heights and signed bytes
within each receipt design on pinned CKB 0.207.0. Both closures returned
100,000,000,000 shannons to the owner under the existing ceilings of
1,900,000 cycles, 1,800 transaction bytes and 256 witness bytes.

| Receipt design | Before closure | Original block | Rollback | Replacement block | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Two Types | 524 | 527 | 524 | 528 | 1,692,623 | 889 | 129 |
| One Type | 505 | 508 | 505 | 509 | 1,692,443 | 852 | 129 |

| Pinned node fixture | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Concentrated, two receipt Types | `27ce298e0e9026a28d1ab8d8d1cbb42a0622aeffe619de4edc556451d0e0cde8` | `a0164f0fdd43c1997a77b374a38d6ce613a4a21948e47ca5870a6de51dbe755c` |
| Concentrated, one receipt Type | `ac2c16c81180f86a12b585b8e6d9628722821c9f0edf7f4ee0543324dc3e2276` | `fcb1d46cd4bad348e74c10f881eceb1ed432b1443237a0b7cc5d4f5ebb14883e` |
| Wallet deadlines | `41f55e4e990dfe9569dec0f019885577a52ccd769029afdc370f220d3e0c21b8` | `6adee313a2e82b18642afdafdb5d1a2f081d1cacb0aa524279992f00b8173253` |

The separate temporal admission report has SHA-256
`d9d38dabfda52f601b8661e0abc2734dd947bb197951868df8228552cbc5d6ec`.
It rechecks the six domains and the historical header control with the
same application, compiler and node binaries as the paired runs.
The three paired checks completed 16 frozen-source bundle replays and
production verification of 24 Architect ELFs. The time, price history and
Cell index suites and the signed CKB-VM Position lifecycle passed 18 tests.

## Compiler, grammar and package tooling findings

The backend gate found stale sidecar identities in the external-verifier
scenario archive after the compiler changes. A fresh run matched all
seven ELF hashes, all ten transaction identities and all expected VM
outcomes. Six artifacts had updated lowering-record, source-map and
bundle digests. The fixture refresh records only those digest changes,
and the owning external-verifier scenario test passes against it.

The parallel finance suite exposed a fixture-directory collision. Two
claim scenarios could construct the same pool genesis transaction under
different private package contexts. The transaction hash alone selected
one shared directory, where the generated SDK manifest could be paired
with the other scenario's metadata. Each scenario now uses its own
evidence namespace and runs under the normal parallel test suite.

The liquidity verifier exposed a contextual-name parser defect. The parser
accepted `let claim = amount;` and then interpreted the reference in
`return (claim);` as the start of a receipt operation. It reported an
unexpected closing parenthesis. The expression parser now uses the next
token to distinguish ordinary `claim` and `settle` names from the prefix
operations. The existing named Cell operand paths keep their AST forms
and type checking. A case combining both ordinary names passes the
formatter and the production ELF build. The locked production builds of
the deployed claim Type and pool Lock produce byte-identical ELFs before
and after the parser change.

| Area | Observed in protocol packages | Proposed change |
| --- | --- | --- |
| Signed decimal literals | Both `private const MIN_TICK: i32 = -4096;` and `let minimum: i32 = -4096;` failed with a type mismatch because the unary expression inferred `u64`. | Fixed contextual `i32` literals and named constant lowering. Lowering uses the existing signed arithmetic representation. The `i32::MIN` case subtracts one from `-2147483647` in typed IR. |
| Numeric conversions | The original compiler rejected a checked `u128 as u64` even when the input was known to fit. The `usize` round trip exposed a missing scalar-to-`u128` widening path and a lost type on `u64 as usize` at a private call. The simulator could not evaluate the signed tick offset. | Implemented guarded unsigned narrowing and explicit conversions between `i32` and all six unsigned types. Same-width `u64` and `usize` conversions retain the target type. The simulator evaluates signed scalar offsets before applying the destination range check. |
| RV64 index argument ABI | A source entry with `witness index: usize` produced an ELF. Its generated builder required length-prefixed hexadecimal bytes, although the language treats the index as a machine-word integer. | Ordinary entries and private calls transport `usize` as one 64-bit word and retain its source type in metadata. Native and generated entry codecs encode eight little-endian bytes. Tests cover the full unsigned range, following fields and optimized and unoptimized VM execution. Cache generation v325 recompiles affected artifacts. |
| Aggregate return ABI | Direct payload enum returns of 17, 33 and 66 bytes exceed the 16-byte limit. Wrapping the wide enum in a record still produced `E2102` in the linked quote probe. Ordinary records with an explicit acceptance flag pass production compilation. | Bind payload-bearing sum results using the fixed-result producer and consumer contracts. Cover cross-package layout identity, return-slot byte checking and independent rejection. |
| Grammar | The numeric factor table using integer `match` patterns was rejected. Exponentiation by squaring is shorter and covers the same admitted tick domain. Boundary checks use `require` in the action and ordinary result values in the library. | The current quote library has no dependency on new grammar. Revisit literal patterns only if a later numeric dispatch site provides a concrete use case. |
| Formatter file selection | A `cellc fmt` invocation naming a single standalone finance fixture rewrote 25 additional tracked fixtures in its parent directory. A two-file reproduction confirmed that `fmt a.cell` also rewrote `b.cell`. | Fixed explicit `.cell` selection for both check and write modes. Directories and `Cell.toml` still select the package's own sources. Regression coverage includes standalone and package-backed files, an invalid unselected sibling, and both package selectors. |
| Package identity tooling | A frozen build of `finance_concentrated_pool` left its dependency lock byte-for-byte intact. The lock held the package source digest. The emitted metadata held the selected entry's compiler source digest. | Builder verification names the missing `[package_build]` table and reports how to record it. The CLI regression builds the real DeFi package in frozen and locked offline modes, compares ELF and metadata bytes, verifies the resulting SDK identity and checks that the dependency graph stayed fixed. |
| Scenario source discovery | Standalone scenario fixtures share a source directory. Two concentrated-finance entry fixtures import packages that are resolved only in their dedicated test harnesses. The backend scenario gate discovered these imports while compiling four standalone fixtures. | Moved the package-dependent entries beside their harness support files. Each harness still installs its entry with an explicit lockfile and dependency graph. |

| Transaction views | The 536-byte candidate state exceeded the 512-byte fixed-view limit. A deployment digest reduced the state to 472 bytes. The typed view also accepts a narrower aggregate field surface than ordinary fixed records, so the key prefix uses flat fields. | Evaluate read-only projections of externally stored fixed records. Require byte-layout and checker agreement before allowing larger or nested projections. |
| Typed temporal access | The old mechanical migration turned a supported `ckb::input_since_at(source::input(0))` call into a projection on a selector without a `since` field. The pool needs the raw global input, including funding Cells with empty data. | Corrected the compiler and LSP migration. `ckb::input_since_at` remains the indexed raw reader for typed and schema-free input selectors. Existing typed-domain operations and the on-chain reader retain their ABI. [Temporal domains](../../CELLSCRIPT_0_30_TEMPORAL_DOMAINS.md#compatibility) |
| Fixed Cell codecs | Pool discovery decoded `PoolState` using a local reader over compiler-emitted layout metadata. A Node.js `Buffer` passed to the generated encoder remained aliased after `slice()`. | Added shared native and generated named-field readers and moved pool discovery to the native reader. Both check the exact size and canonical Boolean values. The generated encoder now copies each field's bytes before reading the next field. Archived pool history and LP portfolio readers still use their fixed offsets. [Native codec](../../../src/fixed_cell_builder.rs) · [Node.js Buffer behavior](https://nodejs.org/api/buffer.html#buffers-and-typedarrays) |
| Builder composition | The native settlement uses one authored asset Type and two standard wallet Lock groups. The [ProtocolBundle materializer](../../../crates/cellscript-ckb-adapter/src/protocol_bundle.rs) requires at least two compiled artifacts. The fixture uses the ordinary signed transaction preflight for the three groups. | Evaluate a common live-resolution and receipt interface for transactions with one authored artifact and admitted external groups. Preserve the group's exact compiled artifact and CellDep bindings. |
| Hash interfaces | `hash_blake2b_packed` adds a CellScript type-domain header. The CKB origin and deployment key use the raw `ckb::hash_data_packed` interface. The production checker rejected an entry that mixed the dedicated `hash_pair` helper with the raw packed call. | The compiler now routes the fixed 64-byte pair through the checked raw hash. The minimal composition and original linked package pass production admission. The artifact cache generation advances with the lowering. |

| Tagged Type-policy calls | A fixed-group `policy-witness-v1` probe rejected the linked tick validator with `E2101`. A linked range quote reproduced the wide-value rejection with an acyclic body. | Admitted `u128`, fixed records, fixed-array arguments, hash values and counted traversal in export-owned helpers. The matched range quote and four tick predicates pass single and tagged dispatch under both compiler settings. |
| Returning child result ABI | Trusted SPAWN admitted a child exit status. The hook also needs to deliver one independently checked decision word. | Added the exact hash-bound `u64-output-v1` adapter with checked byte count, EOF and child status. The standalone checker binds the literal to read-only ELF bytes. [Trusted external verifiers](../../CELLSCRIPT_TRUSTED_EXTERNAL_VERIFIERS.md) |
| IPC and live Cell views | The checker could verify a raw pipe transport fixture, then rejected the same child helpers when the callback also read typed Cells. | Added complete private-frame proofs for inherited FD selection, word writing and descriptor closure. Calls can now compose with checked Cell views under the existing lifetime rules. |
| Frozen builder contract | Declaring a trusted callback finalizes its transaction requirements after the public interface was hashed. A Lock with those requirements failed the independent builder digest check. | The ELF and frozen SDK paths now build the public interface from the finalized requirements. Cache generation v327 refreshes existing cached metadata. |
| Witness bound constants | `witness::bounded_output_type` originally rejected a named `u64` constant as its byte limit. The receipt needs 17,192 bytes for two tapes of at most eight records and a 136-byte donation header. | Bounded witness constructors resolve `u64` module constants through the existing closed unsigned-bound evaluator. The receipt now uses `MAX_TAPE_BYTES`. The resolved owner and size use the same checked lowering as a literal. |
| Bundled package graph | The development gate returned `UPG3001` because the bundled package's lockfile still carried an older root-source fingerprint. | Refreshed the fixture through `cellc lock`. The offline schema-v2 update plan reports `ready`, retains canonical reverse-dependent build units and leaves the checked-in lockfile byte-for-byte intact. |
| Variable proof payloads | A direct witness enum carrying a 14-hash proof passes production verification with a 449-byte fixed slot, including its empty variant. A `BoundedList` probe could not use length or indexing outside its lifecycle use, and a nested record rejected an array of hashes as a fixed field. | Exercise bounded variable-count fixed records through a general read-only witness interface. Specify canonical short/empty encoding, field and index bounds, and generated codec parity. |
| Fixed record calls | A flat private swap-order record reached executable admission with each field marked unavailable after call inlining. Reading the admitted typed receipt and deriving the same scalar values inside the consuming helper compiles and passes independent verification. | Preserve checked field provenance when a fixed record is inlined into a loop caller. Cover wide and Boolean fields together with optimized and unoptimized artifact parity. |
| Entry witness size | A 4,264-byte proof in the pool entry witness failed with runtime error 25. The existing decoder bounds the full serialized `WitnessArgs` at 4,096 bytes. The deployed package carries the checked proof in a signed trailing witness. | Fixed SDK placement diagnostics. The Rust adapter checks the packed witness before inserting the payload. Generated TypeScript exposes `max_serialized_witness_bytes` and `validateEntryWitnessSize(payload, { lock, outputType })` for ordinary `input_type` placement. Both report the raw payload budget and full envelope size. |
| Witness hash paths | The original exact 32-byte read addressed the complete serialized witness, so the mixed receipt derived the final field's payload offset from the full Molecule length. | `witness::bytes32` supports all four bounded owners. The two mixed receipt checks read the midpoint root directly at offset 120 of `output_type`. The tick proof traversal still uses explicit raw witness offsets. |
| Checked module projection size | The combined range proof, position accounting and custody verifier hit the 4 MiB lowering-file limit while its ELF was 169,888 bytes. The actual pool and Position Types fit after dividing their existing transaction obligations. | Profile retained block and edge records and measure whether shared checked helpers can reduce evidence growth. Keep the same byte limit and independent verification when measuring a compact representation. |
| Reusing transaction-view predicates | A public helper taking `InputView<PoolState>` reached V2419 during frozen interface projection. A helper accepting a raw `u64` source selector reached E1016 when it tried to query the Type. The authored position package keeps the index-to-source conversion in its owning helper and passes fixed values across the package interface. | Diagnose unsupported public view parameters before interface projection and identify the source-owning parameter boundary in the raw-selector diagnostic. Preserve current source and owner checks. |
| SDK transaction shape | Standalone transfer and closure contain one custom Type group. The finance example's multi-artifact bundle preflight requires at least two groups. Both operations now use the existing single-action entry codec, SDK signer and node preflight. Zero-liquidity fee collection also exposed a host checkpoint rewrite, now corrected and covered by a complete signed transaction with an empty tick tree. | Expose the single-action and multi-artifact assembly paths in one application-facing builder so callers can reuse deployment and Cell observations across a complete lifecycle. |

Each observation comes from a source or execution probe. It is independent of
the unresolved protocol items above.

An ordinary `input_type` payload can use up to 4,076 bytes when both sibling
fields are absent. With a 65-byte Lock placeholder and a present empty
`output_type`, it can use 4,003 bytes. The Rust regression serializes a packed
CKB witness at the 4,096-byte boundary. The generated SDK checks the same
boundary and reports both byte limits for a one-byte overrun. Supply the final
signature placeholder length when planning the envelope. These checks move a
known runtime failure into the builder. The VM decoder, witness placement and
signed trailing proof continue to use their established formats.

### Unified observation record budget

The price observation fixture reached the checked-module projection
limit when it selected `verify_unified` for `concentrated-swap`.
Both the parent of the matched treasury change and the treasury revision
returned V2400. With the same frozen package closure, a standalone
independent build emitted a 269,976-byte ELF and a 5,033,985-byte
lowering record. Standalone production verification rejected the record
against its 4,194,304-byte limit.

The encoding comparison held the ELF and all decoded record fields
fixed. Short keys alone used 4,336,199 bytes. Fixed-position rows used
4,393,768 bytes. Short keys with full 32-byte digests in base64url used
4,161,458 bytes. Encoding address spans as pairs left more headroom. A prototype
that also numbered block IDs measured 4,019,008 bytes on this record.
The compact table keeps the original block IDs as text and supports
their full existing domain. The implemented table measured 4,064,539 bytes, a reduction of
969,446 bytes. All 7,067 decoded blocks and every other lowering field
matched the baseline. Earlier wire forms remain readable. The compiler
uses the new table after its existing fallbacks and reports V2400 if
the encoded record exceeds the same byte limit.

The ELF rebuilt byte for byte with
`cellc build --frozen --entry-action verify_unified --artifact-assurance
independent --source-contracts --deny-fail-closed`. Independent
`verify-artifact --production --verify-sources` accepted the new bundle.
The emitted metadata compacted from 5,892,982 to 2,982,622 bytes, so
`interface-diff --checked` could consume the same files within its
existing limits. The VM fixture passed for both receipt architectures.
The compiler cache uses generation v346. The CellScript source, ABI,
package resolver, ELF code and Script authorization rules are shared
with the baseline.

The unchanged unified ELF exposed another limit in the node fixture.
The initial code-and-wallet bootstrap transaction measured 540,226
bytes in the block serialization. The pinned CKB transaction pool
admitted up to 512,000 bytes. The SDK now measures signed bootstrap
candidates and commits the longest prefix that fits each time. Each
additional part spends the preceding change and preserves the original
logical ordering of the code and wallet outputs. The fixture registers
the exact code Cells once deployment completes. This is a deployment
tooling correction, with the same observation and escrow Script rules.
The unified lane deployed in two parts of 269,161 and 272,190 bytes
in block serialization. The split lane's original signed transaction
identities and byte sizes stayed identical.
[CKB pool size check](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/tx-pool/src/util.rs#L56-L74)

The fresh pinned-node runs committed 21 cases per split mode and 22 per
unified mode. The unified setup added one deployment transaction. Each
run rejected 15 signed candidates. The split and unified Architect
Swap lowering records occupied 3,944,055 and 4,051,349 bytes. The paired
check replayed 17 Developer bundles from frozen sources in each
architecture and independently qualified 10 split and 9 unified
Architect ELFs. Both architectures committed the same price
observations and external escrow quotes.

| Receipt architecture | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Split | `9aa6cb121266533d13c1bc710dc4239dd9e4f7dea43fd2d9e0da66de1308c97c` | `2b9a152931bf77d404b7ca2df7e16e52da5d8286f9f2395f3c754a17d7305819` |
| Unified | `c4899f730a91d49433fefc73d40a6229e146c2e37c974f3de98ef6ad9d1ebc41` | `b2fff807abf507b1625e1420437d04f1a264c3b5e34592f03f995b41a4212a49` |

### Tagged dispatch for a linked range quote

The fixed-group single-entry and tagged artifacts spend one `QuoteMarker`
Cell and run the same range-amount predicate. The linked finance library
receives four `u128` values and the rounding direction. It returns a 33-byte
`RangeAmounts` record, which the retained comparison helper takes as a
caller-owned result. With optimizations disabled, the result destination
occupies machine argument word 9 and shares a 16-byte outgoing argument
reservation with the final ordinary argument. The result storage itself
belongs to the caller's local frame. The independent checker applies its
existing fixed-result checks to both artifacts and validates the retained
tagged call graph from the typed record.

The matched CKB-VM runs use one locked source closure and byte-identical
inner witness arguments. Forty quotes from the independent BigInt model
cover in-range and out-of-range prices, zero and maximum liquidity and both
rounding directions. Four cases reject a reversed range, excessive liquidity
and incorrect quoted amounts for each asset. The same 44 cases run for
each build, for 176 executions in total.

| Compiler settings | Dispatch | ELF bytes | Serialized witness bytes | Peak successful cycles |
| --- | --- | ---: | ---: | ---: |
| Standard | Single entry | 8,920 | 125 | 28,944 |
| Standard | Tagged policy | 10,272 | 202 | 33,636 |
| Optimizations disabled | Single entry | 13,056 | 125 | 33,267 |
| Optimizations disabled | Tagged policy | 14,408 | 202 | 37,959 |

This is a compiler limitation removed from the tagged dispatch path.
The measured overhead includes selecting a bounded record keyed by Script
identity and dispatch tag. The same call layout, quote and lifecycle run
behind both entry mechanisms. The test exercises a fixed-group marker
transaction. The hook and custody design questions remain separate.

A second frozen package used the same fixed group with the linked
`check_tick_update` predicate. Its single-entry build passed. The tagged
build reached the retained `leaf_hash` helper and rejected its `Hash` ABI
before the follow-up change below.

```bash
cargo test --locked -p cellscript --test finance_concentrated_math \
  tagged_range_quote_matches_fixed_single_entry_in_ckb_vm -- --nocapture
```

### Tagged dispatch for linked tick proofs

The compiler now admits the tick library's fixed-array parameters, local
hash values, packed record hashes and counted loops in retained helpers.
The compiler and the independent checker each recover the counter, its
constant initializer and upper bound, and the exact advance from their
respective control-flow representations. The true branch of the unsigned
range check dominates the one-step advance. This retains the original
loop, fixed-array guards and hash order. Common checks keep their acyclic
profile and the witness formats retain their existing encodings.

One four-tag artifact and four single-entry artifacts spend the same marker
Cell and call the same linked proof predicates. The model supplies 83 cases
covering leaf updates, exact nearest ticks, exhaustion and paired liquidity
changes. Both compiler settings ran all cases on each dispatch, for 332
CKB-VM executions. Malformed roots, signed liquidity and omitted nearer
ticks produce the same results across dispatches. Inner witness bytes match.

| Standard build | Cases | Single ELF bytes | Tagged ELF bytes | Single witness bytes | Tagged witness bytes | Single peak cycles | Tagged peak cycles |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Leaf update | 9 | 16,296 | 41,176 | 718 | 795 | 226,822 | 246,301 |
| Exact nearest tick | 40 | 17,264 | 41,176 | 1,143 | 1,220 | 239,995 | 265,611 |
| Exhaustion | 9 | 16,000 | 41,176 | 618 | 695 | 127,547 | 145,608 |
| Paired liquidity change | 25 | 33,848 | 41,176 | 1,445 | 1,522 | 466,497 | 492,505 |

The tagged ELF contains all four variants. With optimizations disabled it
occupies 42,528 bytes and the highest measured case uses 494,649 cycles.
The added witness bytes are the policy envelope. These runs isolate entry
dispatch and helper transport using the same proof and group rules. They
leave the hook execution and custody alternatives as separate comparisons.

```bash
cargo test --locked -p cellscript --test finance_concentrated_tick_index \
  tagged_policy_and_fixed_single_entries_verify_the_same_tick_proofs -- --nocapture
```

### Bounded midpoint root reads

The two mixed receipts previously read their midpoint root at
`raw.size - tape.size + 120`. They now read `witness::bytes32(tape, 120)`.
The same header guards, root comparison, 32 payload bytes and signed witness
remain in the profile. The bounded read resolves the selected field and
checks the complete 32-byte range before reading it. The independent
checker verifies the helper, binds each machine call's owner and maximum
to the typed view, checks the destination extent and requires a successful
status before the caller uses the result. The checker also proves the
existing bounded hash helper's output when both operations share an entry.
The call uses CKB's partial-read ABI. [CKB VM syscall specification](https://github.com/nervosnetwork/rfcs/blob/master/rfcs/0009-vm-syscalls/0009-vm-syscalls.md#load-witness)

The signed CKB-VM comparison uses the same operation and rejection fixtures
from baseline `2a21375ce`. Each run binds its exact code Cells, so their
transaction hashes and signature costs can differ. Both accepted
transactions trade 8 units for 6 and retain their respective wallet
balances, pool successors and position fee accounts. Each deployment
executes the same seven rejection cases per operation.

| Measurement | Raw witness offset | Bounded field offset |
| --- | ---: | ---: |
| Swap receipt ELF bytes | 157,592 | 157,720 |
| Funding receipt ELF bytes | 103,152 | 103,224 |
| Swap and deposit cycles | 3,373,982 | 3,387,480 |
| Withdraw, swap and reopen cycles | 3,934,895 | 3,919,472 |

The transaction sizes are 6,621 and 7,985 bytes and the witness sizes are
2,959 and 4,323 bytes in both deployments. Both fit the existing transaction
budgets. The receipt lowering records fit the existing 4 MiB file limit.
The candidate reproduced the displayed sizes, cycle counts and outcomes
on a second build. A separate archive reader replayed 15 cases per
operation in a fresh CKB-VM context, for 60 cases across the two versions.
The default uses the field-relative read so the checked field and offset
appear together at the source and machine boundaries. The two whole
transaction cycle deltas measure separately bound deployments.

```bash
cargo test --locked -p cellscript --test finance_concentrated_pool \
  one_position_reinvests_swap_outputs_and_reuses_withdrawn_principal_in_order -- --nocapture
```

The bounded-witness constant probe produced the same ELF as the previous
compiler's literal form. All four witness owners execute in CKB-VM under
standard compilation and with optimizations disabled. Imported aliases
resolve in the module that declares them. The `MAX_TAPE_BYTES` receipt ELF
matches the literal-bound receipt deployed by the pinned node, with
SHA-256 `e868c8a7e599091609e1bfe15b63955faf51b3ef3fcaaa5d42964a14b0697086`.
All six deployed ELFs matched when the node fixture was rebuilt with the
new compiler. It passed 39 cases and used the same 3,772,645 cycles for
the combined swaps and donations. The node report has SHA-256
`e8f5a372f5e4297c69ed09b434d2d9d174622d43c0d4f590b608e6a81e84dd23`.
The business corpus inventory records the revised source digest.

The signed-literal regression checked seven witness values from `i32::MIN`
through `i32::MAX` in CKB-VM, under both standard compilation and disabled
optimization. The independently checked ELF exercised named constants,
locals, a fixed array, a private call, a return and a cast. It also checked
the boundary between tick values `-4097` and `-4096`. Source tests reject
`-2147483649` in declarations, returns, arguments and casts. The source
optimizer retains the unary literal until lowering can read its expected
type.

The direct CLI builds for a named bound, an annotated local bound and
the earlier spelling `-(4096 as i32)` emitted the same 1,440-byte ELF.
Its SHA-256 was
`d1625e507ee67148222400eb8b0ea8a4e23c681fc777a6ceaae674a787ba47ee`.
The named and local artifacts both passed independent source and lowering
verification. The compiler library, frontend boundaries, allocated runtime
and concentrated math suites passed 1,342 tests in total. The browser
language-service build check passed for `wasm32-unknown-unknown`.

For checked wide casts, typed IR compares the same `u128` value with
the destination maximum before publishing the scalar low limb. Direct IR
admission verifies that the move follows the successful range branch.
Both the simulator and CKB-VM return error 20 when a represented unsigned
value exceeds the target range. Boundary tests exercise five target types,
both compilation modes, a copied collection value, and an out-of-range
constant. The price fixture uses the new cast for every accepted
concentrated tick price before comparing the round-tripped value with
the independent BigInt model.

The concentrated math suite passed all 8,193 admitted tick prices with
the checked cast. The independent artifact checker rejected a recorded
bound one unit above the destination maximum after the fixture's
identities were recomputed. The compiler, allocated runtime, artifact
checker and finance test targets passed 1,617 Rust tests in total.

The signed conversion regression runs 200 cases in the simulator and the
same 200 cases in independently checked CKB-VM artifacts. It covers both directions
between `i32` and `u8`, `u16`, `u32`, `u64`, `usize` and `u128` with
optimizations enabled and disabled. Inputs include the signed endpoints,
negative offsets, the two smallest unsigned upper bounds, and values with
nonzero upper limbs. The tick example computes a signed index from the
named lower bound and converts a separate wide subtraction only after
the subtraction has finished. The typed checker requires the inclusive
comparison and its existing error-20 failure edge.

A fresh submodule checkout was also attempted. The configured
`dob-evo` remote refused to serve the pinned object
`d4fbb963e64d5810bf132a2bed6cb56cbf8217bf`. The benchmark, website and
editor pins checked out successfully. Reproducing the optional DOB profile
from a clean clone requires making its pinned object available.

After moving the concentrated-finance fixtures, the scenario command
compiled six sources and completed four scenario/backend runs. The
separate math and sparse index packages still passed all 8,516 math
vectors and 58 VM proof cases. The checked tick-to-price entry emitted a
3,624-byte ELF and used at most 8,742 cycles on a successful model vector.

The backend preflight also found a stale business corpus digest from
earlier SDK changes. The native inventory tool recalculated it over the
same 94 evidence files and the configured NovaSeal revision
`611b104f3b9a5749e6247c6c6cd2f79ecb265a4c`. The regenerated candidate
digest is
`0xb8498595d5d63b9282b94a977f8cfaccdf45878887b93ba4a3a40e797d8908b5`.

The concentrated-pool SDK workflow used the same `verify` entry and
production options in both modes. The frozen build left `Cell.lock` unchanged.
The locked offline build added the build identity and preserved the existing
dependency pins and exact output bytes. The SDK reported `lockfile_verified`
for artifact `0922bb818ec21edae953996266b6d1f6fb33740119509bc72b491197852479f9`
and metadata `8b79d405968e90584aeef55cc0566a1b7a60ba4a9ff0d61a302aa340c6626616`.
TypeScript 5.4.5 built the SDK offline. Ten generated tests passed and the
bounded-output test was skipped because the selected entry has no such plan.
The SDK also round-tripped both 472-byte, 27-field concentrated pool states
spent by the recorded idle-donation transactions. The generated encoder
preserved each original field when the caller later changed a Node.js buffer.

The constant-product split fixture passed all 21 cases on the pinned node
with the shared Rust decoder. All five splits retained their established
amounts, including the rebuilt exact-output quote. The generated TypeScript
codec decoded and re-encoded all 12 pool state inputs byte-for-byte.
The resulting `finance-node-report.json` had SHA-256
`217adfa436e1ee27c63c8ec7fb4654dda73cec32b95727f4262f254daa0d30af`.

## Hook execution alternatives

Both deployments execute the same check-only A-for-B swap predicates against
the actual pool input and successor. They share the quoted amounts, owner
authorization, pool Type identity, predecessor binding, revision and custody
requirements. The pool calls one pinned child on each side of its ordinary
swap check. The receipt Type runs the same two predicates and commits their
approved results to the exact spent OutPoint, both state data hashes, the
pool Type hash and the operation and permission tags. The pool requires the
exact receipt Type, its pool argument and its canonical data hash.
[Hook packages and fixture](../../../examples/finance/hook-policy/README.md)

Full signed transactions ran through CKB-VM. Both variants settled reserves
of 105,000 A and 476,259 B and wallet balances of 9,895,000 A and 9,523,741 B.
Both rejected an input above the before-hook bound and depletion above the
after-hook bound. The pool rejected a substituted child and a missing or
predecessor-mismatched receipt. The child ABI suite separately checks missing
and extra data, wrong results and nonzero exit status. Changing the pinned
ELF literal while preserving the typed declaration fails artifact checking.

| Deployment | Full transaction cycles | Transaction bytes | Witness bytes | Additional occupied capacity |
| --- | ---: | ---: | ---: | ---: |
| Exact children | 3,271,531 | 2,669 | 321 | 0 CKB |
| Separate Type receipt | 3,109,846 | 3,000 | 337 | 276 CKB |

The Type receipt saved 161,685 cycles for this swap and used an additional
331 transaction bytes. Its occupied capacity is reclaimable under the holder
Lock when the receipt is spent. The child design consumes transient process
resources and leaves no receipt Cell in this stateless profile. Both persistent
deployments below add an authenticated Cell transition. The word transport,
frame checks and frozen interface fixes above are reusable compiler and
verification work. [Measured stateless revision](https://github.com/CellScript-Labs/CellScript/commit/4b6b8748f5fa8d4c7252f824eb6caa8832456d2f)

### Persistent state in both deployments

The pool initializes one Hook State Type at its own native Type ID genesis.
The state pins the full pool Type Script hash. The Pool Lock pins the state
Type and state Lock code identities, plus the two callback code hashes in the
child route. The ordinary pool rules preserve that Lock across succession.
This profile fixes the subscription and permissions at creation.

Both implementations consume and replace the exact 80-byte Hook Cell with
unchanged Type, Lock and capacity. The state Type checks the co-spent pool's
versioned entry witness for the subscribed operation. The successor advances
the Hook counter and records the pool revision. Its transcript includes the
spent Hook OutPoint and data hash and the approval hash that binds both
callback results to the actual pool transition. The child route checks the
callback results in the pool Lock. The receipt route checks both predicates
inside the state Type. Both routes use the same state transition predicate.
[Persistent Hook contract](../../../examples/finance/hook-state/README.md)

The signed fixture created the Hook Cell, applied two subscribed swaps and
ran a reverse swap between them. The reverse swap advanced the pool revision
without consuming the Hook Cell. Both deployments finished at Hook counter 2
and pool revision 3, with reserves of 109,781 A and 455,585 B and wallet
balances of 9,890,219 A and 9,544,415 B. The ProtocolBundle materializer
reconstructed the accepted signed transactions byte for byte before full
CKB-VM execution. The rejection cases cover duplicate and nonzero genesis,
missing state, a substituted successor Type, a skipped counter, a replayed
transcript, an unpaired spend, a change in capacity, an unsubscribed state
advance and the two callback limits.

| Persistent deployment | Revision 1 cycles | Revision 3 cycles | Transaction bytes | Witness bytes | Hook capacity |
| --- | ---: | ---: | ---: | ---: | ---: |
| Exact children with a state Type | 3,381,175 | 3,375,080 | 3,065 | 337 | 186 CKB |
| State Type with callback checks | 3,138,576 | 3,151,024 | 2,991 | 337 | 186 CKB |

Both architectures carry the same state and witness bytes. The Type route
saves 74 serialized bytes by carrying two fewer child CellDeps. In this
fixture it also saves 224,056 to 242,599 cycles by evaluating the predicates
in the existing state Type group. State ownership is shared across the two
designs. Placement of the callback checks accounts for the comparison.
[Measured single-swap state revision](https://github.com/CellScript-Labs/CellScript/commit/610245bb74315599d9d3b3f47c0e8ad979ebf950)

The finance ProtocolBundle fixture now uses the selected entry exported by
each frozen package. The previous fixed entry name could describe the wrong
action or Lock when the state and holding entries used different names.
The state Type's read of the pool entry uses the existing bounded witness
ABI. It binds the exact version, extent, mode and role bases. A typed
projection of a named peer entry's witness fields could derive those offsets
from its frozen ABI when additional operations are admitted.

### Ten check-only lifecycle callbacks

The constant-product lifecycle profile assigns distinct before and after
selectors to initialization, liquidity addition, liquidity removal, swaps
and donations. The signed Pool Lock witness identifies the exact mode and
both physical pool coordinates. The Hook approval binds that mode, both
pool data commitments, the original pool OutPoint and the ordered selector
pair. The persistent transition then binds the exact Hook predecessor.
Genesis records the initialization approval. Each continuation increments
the same counter and keeps the Hook Cell's Type, Lock and capacity.

The pool requires both pinned child results or the participation of the
pinned state Type that runs both callbacks itself. The predicates and state
transition are shared CellScript functions. The implementation uses the
existing exact-child result ABI and bounded entry witness, and needs no
new grammar or package resolver behavior. The Pool Lock's mode check and
the peer Type's explicit `CSARGv1` read use the same fixed witness contract.
[Lifecycle contract and fixture](../../../examples/finance/hook-lifecycle/README.md)

The distinct `verify_lifecycle` Lock enables a donation from authenticated
wallet inputs to the continuing pool reserves. It uses the same reserve
lineage, signing and refund rules as the ordinary pool and preserves LP
supply. The ordinary `verify` entry retains the earlier mode boundary.

The signed comparison executes eight transactions per deployment, covering
both swap directions and both amount modes as well as initialization, adding
liquidity, removing liquidity and donating. ProtocolBundle reconstruction
preserves the signed bytes. The CKB-VM fixture rejects a missing Hook Cell,
a reversed selector pair on every operation, and a donation with a witness
amount that differs from the actual reserve credit. Both deployments settle
with reserves of 111,995 A and 540,128 B, LP supply 244,966 and Hook counter
8. The two wallets finish at 9,897,548 A and 9,507,667 B, and 9,990,457 A
and 9,952,205 B, respectively.

| Operation | Child cycles | State Type cycles | Child transaction bytes | State Type transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Initialize | 3,370,672 | 3,109,728 | 3,513 | 3,439 | 373 |
| Add liquidity | 3,556,264 | 3,277,824 | 3,363 | 3,289 | 353 |
| A-for-B exact input | 3,437,291 | 3,162,251 | 3,065 | 2,991 | 337 |
| B-for-A exact input | 3,447,864 | 3,151,549 | 3,065 | 2,991 | 337 |
| A-for-B exact output | 3,451,902 | 3,168,570 | 3,065 | 2,991 | 337 |
| B-for-A exact output | 3,432,975 | 3,184,643 | 3,065 | 2,991 | 337 |
| Donate | 3,424,533 | 3,165,546 | 3,065 | 2,991 | 337 |
| Remove liquidity | 3,521,830 | 3,231,681 | 3,323 | 3,249 | 357 |

The two routes use identical witness lengths and 186 CKB of occupied Hook
capacity. The state Type route saves two CellDeps and 74 serialized bytes
on each transaction. It saves 248,332 to 296,315 cycles for these operations.
The fixture covers one hooked pool at fixed transaction roles. Cross-pool
Hook composition requires its own scope and transcript evidence.
[Measured lifecycle revision](https://github.com/CellScript-Labs/CellScript/commit/8fa2c45aafb618cc466671961287088254212880)

The [pinned-node fixture](#pinned-node-check-only-lifecycle) extends the
check-only evidence to both assurance modes. Returned deltas use the
separate [inventory result profile](#permissioned-inventory-return-deltas)
and its signed asset and vault checks.

### Governed and per-swap fees

The opt-in constant-product deployment binds an immutable governor Lock and
the exact FeeState Type at pool genesis. A governance update consumes that
FeeState and a signed governor funding Cell, increases the epoch by one,
and preserves the Type, Lock, capacity and the latest trade record. The two
configured rates are bounded to 0–1,000 basis points. Exact-input swaps use
the current base rate. The fee permission selects the configured
exact-output rate for an authenticated exact-output operation.

The user signs the rate and epoch together with the ordinary limit and role
fields. The receipt commits the full entry payload, the authentic pool and
FeeState predecessors, and the actual pool successor. The child architecture
uses the exact hash-bound `u64` callback result. The Type architecture checks
the same decision in the mandatory continuation of the FeeState Type. Both
use the ordinary constant-product rounding and custody checks after choosing
the rate. The fee selection is a private typed input to pool settlement, and
the existing fixed-fee Lock selects its committed rate.
[Fee policy and independent equations](../../../examples/finance/fee-hook/README.md)

The fee decision uses the existing checked child result and bounded witness
transport. The fee Type checks the exact version and byte length of the
signed entry. A typed peer witness projection could derive the mode, rate
and epoch fields from the frozen ABI when other pool layouts are admitted.

Each deployment executes two signed policy updates and six signed swaps in
CKB-VM. The fixture reconstructs the signed transaction bytes through
ProtocolBundle and compares the amounts against the independent BigInt model.
The fixed-fee control rejects a balanced settlement priced at another rate,
including a version with appended dynamic quote words. Both dynamic routes
reject unauthorized updates, skipped or stale epochs, governor changes,
a fee that would consume the entire input, an unauthorized rate on an
otherwise balanced swap, a replayed receipt and a violation of the signed
input or output limit.

| Epoch and operation | Fee in bps | Gross input | Output | LP fee numerator over 10,000 | Child cycles | State Type cycles |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 · A-for-B exact input | 75 | 3,000 | 14,457 | 225,000 | 3,276,609 | 3,135,862 |
| 1 · B-for-A exact input | 75 | 2,500 | 523 | 187,500 | 3,274,122 | 3,140,830 |
| 1 · A-for-B exact output | 125 | 1,093 | 5,085 | 136,625 | 3,282,078 | 3,147,666 |
| 1 · B-for-A exact output | 125 | 5,898 | 1,234 | 737,250 | 3,242,905 | 3,145,029 |
| 2 · A-for-B exact input | 0 | 877 | 4,153 | 0 | 3,277,231 | 3,147,873 |
| 2 · B-for-A exact output | 1,000 | 2,912 | 555 | 2,912,000 | 3,281,173 | 3,125,882 |

Both deployments finish with reserves of 102,658 A and 487,615 B, wallet
balances of 9,897,342 A and 9,512,385 B, and LP supply of 223,606. The fee
state commits epoch 2 with 250 CKB of occupied capacity. The State Type
route saves one child CellDep, 37 transaction bytes and 97,876–155,291
cycles per swap. Both use 353 witness bytes. The trading fee remains in the
pool reserves. Protocol and extension fee liabilities are zero in this
profile. [Measured governed-fee revision](https://github.com/CellScript-Labs/CellScript/commit/a19fde5d1acfe4e6fd084ecf3b6f47fcee5e79d6)

### Protocol beneficiary accrual and collection

The protocol treasury is a separate Type with two asset vaults. The pool
pins all three cells at its native Type ID genesis and fixes the beneficiary
Lock and protocol share for that deployment. Fee governance continues to
control the trading rates through the distinct FeeState. The vault Lock
requires the exact ProtocolState Type as an input, and that Type checks
the two spent vaults against the spent ProtocolState OutPoint. A token
output with the same Lock, Type and amount cannot substitute for either
vault.

The pool uses rational input pricing and credits the sold reserve with
gross input less the protocol cut. The cut is the floored protocol share
of the whole-unit fee. The treasury Type checks this exact increase in the
sold asset's vault and leaves the other vault unchanged. The pool and
treasury both check the committed gross input, including the amount
actually solved by the exact-output quote. The treasury receipt commits
the bounded gross input witness and the FeeState successor so the signed
output binds both decisions to this transaction. The corresponding SDK
function exposes the priced-input numerator, whole fee, protocol credit
and incoming reserve credit. [Protocol treasury and equations](../../../examples/finance/protocol-fees/README.md)

Collection spends the protocol custody under the beneficiary's own Lock
and pays the exact accrued amounts or a partial withdrawal. The pool and
FeeState remain live during collection. Token vaults retain their
capacity, Type and Lock. Both hook architectures use the same protocol
accounting, LP treatment and collection rules. Separate custody removes
the pool reserves from the beneficiary's authority. It adds three live
Cells per pool and makes a collection and a swap against the same treasury
predecessor mutually exclusive. These costs apply to both hook routes.
The extra child dependency belongs to how the child route executes the
fee policy. The receipt and gross-input witness use existing fixed and
bounded ABI facilities.

The signed fixture uses a 2,500 bps protocol share and compares both routes
to the same independent BigInt model. The LP column counts the whole-unit
fee remaining in reserves. Any fractional fee also stays in the reserve.

| Operation | Fee in bps | Gross input | Output | Whole LP fee | Protocol credit | Child cycles | State Type cycles |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A-for-B exact input | 75 | 3,000 | 14,457 | 17 | 5 A | 3,496,210 | 3,398,278 |
| B-for-A exact input | 75 | 2,500 | 523 | 14 | 4 B | 3,522,816 | 3,362,102 |
| A-for-B exact output | 125 | 1,093 | 5,085 | 10 | 3 A | 3,522,221 | 3,377,035 |
| B-for-A exact output | 125 | 5,898 | 1,234 | 55 | 18 B | 3,484,646 | 3,379,014 |
| A-for-B below the protocol rounding threshold | 75 | 8 | 37 | 0 | 0 | 3,504,565 | 3,355,650 |

The State Type route saves one callback CellDep, 37 serialized bytes and
97,932–160,714 cycles per swap. Both routes use 421 witness bytes per swap.
Both finish with 102,336 A and 488,797 B in the pool and 223,606 LP units
outstanding. The beneficiary collects 3 A and 2 B first, then 5 A and 20 B.
Both routes use 3 A from the first payout to fund a fully backed claim.
The state and vaults retain 61,400,000,002 shannons through final
collection. The four collections use 1,756,995–1,775,398 cycles and 165
witness bytes each. The fixture carries the child route's unused callback
CellDep into collection, giving 2,248 transaction bytes instead of 2,211.
The signed negative cases cover a different funding origin, missing
custody, substitution of an equal-looking vault, over-accrual, an incorrect
gross amount with a recomputed receipt, collection by the rate governor,
payout redirection, a vault spend without ProtocolState, capacity
extraction and collection after depletion.
[Measured token-vault revision](https://github.com/CellScript-Labs/CellScript/commit/580a473356a4a2c93a7c0c087548e39f3453e459)

### Owner-funded native pool storage

An optional page binds the owner's full Lock, pool Type and controller Lock
to an origin input. It grows from one authenticated pool snapshot to two
after a confirmed native swap. Each new record binds its revision and exact
data hash to the matching live pool CellDep. The owner can contract the
page to its latest snapshot or close it. These transactions spend only
the page and one to four plain owner funding Cells. The independent
capacity calculation uses the signed outputs, their data and resolved
inputs. The page has no tradable balance and its occupancy refund returns
to the owner's Lock. A separate wallet input covers the fee.

Co-locating these records in the existing state or reserve would violate
their exact 264- and 112-byte contracts and their capacity-preserving
successor rules. A separate Type couples ownership to storage while leaving
the market's custody path independent. It adds one live Cell and requires
a live pool dependency when publishing a snapshot. The pool and both
reserves retained their post-swap OutPoints and Cell bytes throughout
expansion, contraction, closure and closure reinclusion. This profile
leaves retirement of the permanent minimum LP inventory to a separately
deployed market with explicit retirement rules.

The signed VM fixture rejects a fabricated origin, superfluous principal
in the page, a fifth funding fragment, a snapshot from the wrong revision,
rewritten history, a foreign fee sponsor, a redirected refund and an
inconsistent fee. The pinned node rejects signed history replacement,
foreign funding and redirection through the named storage Type. It
restores the exact page and wallet inputs after truncating the first
closure and reincludes the identical signed closure into a different block.

| Operation | Occupied page capacity after operation (CKB) | Transaction bytes | Witness bytes | CKB-VM cycles on the node |
| --- | ---: | ---: | ---: | ---: |
| Open with four funding fragments | 198 | 1,290 | 269 | 1,719,404 |
| Expand | 238 | 1,194 | 237 | 1,719,474 |
| Contract | 198 | 1,117 | 237 | 1,686,060 |
| Close and repeat identical closure after rollback | 0 | 851 | 237 | 1,700,876 |

Each signed storage transaction pays 100,000,000 shannons in network fees.
The Developer and Architect runs use the same lowered executable and
signed transaction bytes. The paired checker replayed six Developer
bundles and verified all eight Architect ELFs with their frozen sources.
The Developer node report SHA-256 is
`6fa4ef718988b91ac636278a2eb523c37f61688c87cb71eeb92a61feba0fb015`.
The Architect node report SHA-256 is
`6e7e4434b352c599d77c74c4dc10099e34ee5d0bad4df7d956aa201cf30f2f5c`.

#### Named fixed fields under the same storage policy

The initial storage package represented its snapshot records as arrays
of length one or two. A direct named field failed at typed Cell view
admission even though its record had a fixed packed layout. The compiler
now admits that layout for a direct member, copies exactly its packed
bytes into owned storage, and carries the nominal extent through the
ordinary helper ABI. The standalone checker independently reconstructs
the field width and verifies the checked load and copy. The Rust and
generated TypeScript codecs use the same metadata contract. Cell storage
and ordered snapshot rules remain explicit in the contract source.

The same compiler and pinned node ran the original array layout from
`1d2193eed` and the direct `first` and `latest` fields. Both layouts
preserve the 72-byte and 112-byte page encodings, the owner, the exact fee,
and both pool reserves
and LP supply. Both produce the same rejection codes for a foreign
sponsor, a history replacement and a redirected refund. Both restore the
same consumed inputs after rolling back closure and reinclude the original
signed transaction. Within each layout the Developer and Architect runs
produce identical signed transactions. Across layouts the separately
deployed storage Types have different code identities.

| Operation | Array fields (cycles) | Named fields (cycles) | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: |
| Open with four funding fragments | 1,719,404 | 1,720,995 | 1,290 | 269 |
| Expand | 1,719,474 | 1,707,385 | 1,194 | 237 |
| Contract | 1,686,060 | 1,708,889 | 1,117 | 237 |
| Close | 1,700,876 | 1,690,361 | 851 | 237 |

The storage ELF dropped from 24,280 to 22,352 bytes. The four operations
spent 1,816 more aggregate cycles with named fields. The named profile
expresses the two snapshot roles separately in source and in the SDK.
Both profiles retain the separate owner-funded storage architecture.
The source grammar and package resolver use their current contracts.

| Layout | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Arrays | `f5941f961ac5e6834e0cc83d24c004fd8dcaac9cfcf6e00d81345e4c121d80dc` | `4d16f86cdb858c356951ab4810ef3ee02ab4fd45bab2fd0400e0628f01baef80` |
| Named fields | `f0417797f3ffe3f9e9173b04d9b9ef5e1d81c9808cb81759413446cbfbba094c` | `435c5225fcf0d1058821fdc5dd874b3f7371bab18990f306b0921bb4cf6f0b56` |

[Storage package](../../../examples/finance/native-pool-storage/README.md) ·
[Paired node commands](../../../examples/ckb-sdk-builder/README.md#native-pool-storage-capacity)

### Native pool retirement

The opt-in deployment lets its genesis owner retire a native CKB/token
pool after every public share has been redeemed. The drain consumes the
authentic reserve siblings and burns the remaining 1,000 minimum shares.
The same owner receives 316,228 shannons of residual native principal
and four base units of the token in the signed fixture. Reserve and
minimum-share funding returns separately after paying the token output's
occupied capacity. The release deletes the Type ID and refunds the
marker deposit. The owner's plain wallet inputs fund the two network
fees. Both actions verify capacity and recipient against actual Cells.

| Signed transaction | CKB-VM cycles | Transaction bytes | Network fee in shannons |
| --- | ---: | ---: | ---: |
| Two-stage drain and burn minimum LP | 2,976,819 | 1,741 | 100,000,000 |
| Two-stage release of the state deposit | 2,720,130 | 789 | 100,000,000 |
| Atomic retirement | 3,024,967 | 1,339 | 100,000,000 |

The complete-transaction VM rejected nine candidates per design,
including premature retirement, an unrelated native reserve with
identical bytes under the same Lock, foreign funding, an incorrect fee
and redirected payouts. Both designs split, transfer and recombine a
public position of exactly 1,000 shares before the final redemption.
The frozen Developer and explicit Architect builds produced identical
executables for each entry. The Architect independently checked its
lowering record, source map and source bindings. The retirement
implementation uses the existing grammar, package resolver, witness
format and exact Script checks.

The two transactions reuse the original reserve and LP validators.
Both require an authentic successor while consuming their Cells.
The atomic deployment uses dedicated reserve, LP and minimum-share
entries to admit zero successors under the same custody rules. All
four atomic entries are selected at deployment. Direct builds of the
ordinary reserve and LP entries produced byte-identical ELFs after
exposing their validators for reuse.

The first two-stage private-node qualification used four fragments for
the drain and a fifth for the release. Its recovery restored nine
original inputs after truncation.

#### Matched private-node comparison

Four runs fix the CKB binary, genesis, compiler, host application sources,
initial reserves, public-share redemption and the four owner funding
fragments. The staged design spends three fragments in its drain and
one in its release. The atomic design spends all four together. Both
return the same pre-fee value to the same owner. The drain accounts for
185 CKB of native reserve occupancy, 316,228 shannons of native
principal and four token base units. The token payout occupies 142 CKB.
Both designs return the 1,000 CKB state deposit upon completed retirement.

| Committed path | Node cycles | Transaction bytes | Witness bytes | Network fee in shannons |
| --- | ---: | ---: | ---: | ---: |
| Two-stage drain | 3,011,513 | 1,846 | 329 | 100,000,000 |
| Two-stage release | 2,727,267 | 826 | 249 | 100,000,000 |
| Two-stage total | 5,738,780 | 2,672 | 578 | 200,000,000 |
| Atomic retirement | 3,037,742 | 1,444 | 345 | 100,000,000 |

Atomic retirement saves 2,701,038 cycles, 1,228 transaction bytes and one
fee over the completed path in this fixture. It requires deploying the
new reserve and LP code and avoids leaving an intermediate pool Cell.
The two-stage design reuses the ordinary reserve and LP programs and
allows the owner to recover the state deposit later. The different
successor rules are contract and deployment choices. Both layouts use
the same compiler, grammar, resolver and generated witness contract.

Each run rejects six signed candidates and restores eight exact
pre-retirement inputs after rollback. The original signed bytes commit
again in different blocks and generate the same output OutPoints.
The comparison replays four frozen Developer bundles for the two-stage
design and three for the atomic design. Each Architect run independently
verifies seven package artifacts and their source bindings.

| Design | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Two-stage | `4c133a1a44cb026fbf3c4184da3a6921ee87eb9227b6caa51ee33df2ff0e4159` | `bac6efbbe2f824d055790575e31d019e2ea323ac5826eac143d9932662ad65e1` |
| Atomic | `1e7ded086c5da8aecd6e07bf4e23a92c976bc3f0687c03a2d42445069f2200d5` | `456369d5cbe366b3dc904b1a853be4e9280ca4bf79ea83b0ac5a214931c944d6` |

[Two-stage package](../../../examples/finance/native-pool-retirement/README.md) ·
[Atomic package](../../../examples/finance/native-pool-atomic-retirement/README.md) ·
[Paired node commands](../../../examples/ckb-sdk-builder/README.md#native-pool-retirement)

### Native protocol custody and wallet liquidity

The mixed CKB/token profile uses an untyped native vault. The vault stores
its accrued principal in shannons above its own occupied capacity. A
collection pays the exact reduction in principal above the beneficiary
output's occupied capacity. The token vault continues to preserve its full
capacity. The same ProtocolState and vault Lock enforce sibling custody,
beneficiary authority and balance preservation in both fee routes.
[CKB capacity](https://docs.nervos.org/docs/tech-explanation/capacity)

Wallet deposits and redemptions dispatch to the existing proportional
pool checks with both fee-quote fields set to zero. Each leaves the
FeeState and both treasury vaults live at their existing OutPoints.
The CKB/token fixture deposits after a swap and resumes swapping from
the pool successor. Its final two transactions that change liquidity
redeem the new LP position in two parts. The genesis LP stays live.

| Operation | Fee in bps | Gross input | Output | Protocol credit | Child cycles | State Type cycles |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| CKB-for-token exact input | 75 | 2,000,000,000 shannons | 19,092 tokens | 3,750,000 shannons | 3,446,664 | 3,324,941 |
| Token-for-CKB exact input | 75 | 8,000 tokens | 844,743,400 shannons | 15 tokens | 3,435,099 | 3,321,981 |
| CKB-for-token exact output | 125 | 535,414,920 shannons | 5,000 tokens | 1,673,171 shannons | 3,436,010 | 3,318,891 |
| Token-for-CKB exact output | 125 | 9,664 tokens | 1,000,000,000 shannons | 30 tokens | 3,469,438 | 3,333,294 |

Each route mints 2,432,696 LP units, redeems 1,000,000 units, and then
redeems the remaining 1,432,696 units. The original 158,113,883 LP supply
remains outstanding. The final pool has 50,705,113,417 shannons and
493,337 tokens. The beneficiary collects 5,423,171 shannons and 45 tokens
in two withdrawals. Both retain 54,900,000,001 shannons of custody
capacity after depletion. Signed mutations are rejected when genesis
overfunds the empty native vault, when a swap underfunds it by one
shannon, when a payout exceeds the liability reduction by one shannon,
or when a deposit supplies a swap fee quote.

The swaps use 3,945 bytes on the child route and 3,908 on the State Type
route, including 413 bytes of witnesses in both cases. The State Type saves
113,118–136,144 cycles on these swaps. The fixture also carries the unused
callback dependency into child-route liquidity and collection transactions.

The signed fixtures compile and freeze the deployment-specific Pool Lock
for each route and exercise the existing ProtocolBundle builder. Native
vault backing and beneficiary payouts use the existing CKB capacity ABI.
The LP route reuses the existing pool rules.

### Governed concentrated LP fees

A governed pool binds a live, exact-code FeePolicy Type in its immutable
pool key, along with the network, fee ceiling and operation permission.
A standard CKB SighashAll Lock authorizes versioned updates. Every update
keeps the policy Type, Lock, network and capacity. The swap receipt reads
the policy as a live CellDep and checks the signed policy revision and
applied rate. The exact-input path uses the configured base rate. The
exact-output path uses the separately configured rate. Both configured
rates must fit the pool ceiling.

The immutable pool key defines which rates can govern the deployment.
Moving the current schedule to a separately governed live Cell gives
trades a shared read-only dependency and gives governance a small,
independently authorized state transition. A trade applies the same
price, reserve, position and per-step rounding rules for a given effective
rate. The fixture checks them against the independent Rust swap model.
The realized LP fee increases the sold asset's Position fee inventory
and advances the eligible range's fee growth. Protocol and extension
buckets and Claim backing remain outside this fee authority. The SDK
replays the actual effective rate when reconstructing historic ticks.

| Signed settlement | Applied bps | Gross | Payout | LP fee | Node cycles |
| --- | ---: | ---: | ---: | ---: | ---: |
| Initial B for A, exact input | 0 | 56 | 52 | 0 | 2,944,305 |
| A for B, exact-output rate after update | 900 | 28 | 24 | 4 | 2,927,604 |
| B for A, updated base rate | 300 | 24 | 18 | 2 | 2,950,764 |

Every trade crossed tick 4,156 and used 5,337 signed transaction bytes
and 2,405 witness bytes. Both assurance paths committed 11 transactions.
The policy Type rejected a changed governor. The receipt Type rejected a
stale revision and a missing policy dependency. Each rejection used a
signed candidate. The paired checker reconciles the actual reserve,
principal and wallet movements with the exact applied rate, LP fees and
crossed tick. The Developer path replays eight ProtocolBundles from
frozen sources. The Architect path independently verifies seven deployed
ELFs and their source bindings.

The previous independent checker counted 18 lifecycle markers at a
single machine address against a 16-marker bound. Sixteen of those
markers were paired boundaries for optimized source jumps with zero
machine instructions. The checker now charges those aliases to the
total marker budget, retains the executable marker cap and validates
each jump against its typed successor. The old checker rejects the
same ELF and evidence with `V2420`. The fixed checker admits the
byte-identical ELF with the existing proof obligations. The correction
changes checker accounting and the native compiler cache identity.
This integration uses the existing grammar, entry ABI and package
resolution rules.

| Assurance | Node report SHA-256 |
| --- | --- |
| Developer | `682b84502c57c7b404651939d681c3dc0300937595ee6effc92eae5fc869dd5c` |
| Architect | `c41862c77dc877971a38baff7a6eb7e1bb3ee9e85a9385581fa82169dcee0339` |

[Policy package](../../../examples/finance/concentrated-fee-policy/README.md) · [Node and paired assurance commands](../../../examples/ckb-sdk-builder/README.md#governed-concentrated-fees)

#### Live concentrated fee policy quotes

The SDK discovers the current policy from the exact Type hash committed
in the pool. It decodes the deployed policy's generated layout and
checks the network, governor signing code, fee ceiling, share and
beneficiary. The swap builder reads the authenticated pool and tick
state at the same tip, applies the observed rate for the order's amount
mode and attaches the exact policy dependency. A final liveness check
covers both the policy and its code Cell before signing.

The fixture replaces a quote's fee policy through a signed governance
update. It observes the prior dependency as spent at the new tip, then
prices the next swap from the continuing policy. The paired evidence
check binds the SDK quote to the signed pool predecessor, tick root,
policy OutPoint, applied rate and treasury share.

In-pool and independent-vault custody use the same fee policy discovery
and swap math. Custody determines which Cells hold and pay the protocol
fees. Live quotation fixes the SDK's reliance on rates held by the
fixture. It uses the existing compiler, grammar, entry ABI and package
contracts.

The custody comparison now counts financial cases separately from
deployment. It checks the leading committed bootstrap transactions in
their declared order and verifies that their outputs are untyped.
This lets it compare the same swaps and collections when the private
node packs code deployment and wallet funding into more than one
transaction. The financial case, Script and accounting checks still
operate on the complete signed transactions.

Six runs on pinned CKB 0.207.0 and CKB SDK Rust v5.1.0 exercised
three live-quoted swaps each. The governed-only pool applied
`[0, 900, 300]` bps across the initial base, exact-output override and
updated base orders. Both custody deployments applied
`[800, 900, 300]` bps to their matching orders.

| Treasury swap | In-pool cycles | Independent-vault cycles | In-pool signed bytes | Independent-vault signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Initial base | 2,998,027 | 3,353,451 | 5,345 | 6,824 |
| Exact-output override | 3,031,051 | 3,351,268 | 5,345 | 6,824 |
| Updated base | 3,035,852 | 3,033,726 | 5,345 | 5,382 |

The updated base swap accrued zero protocol fee under per-step
rounding, so the independent-vault path required no vault spend.
Both treasury deployments matched fee rates, trader payouts, principal,
liquidity, LP fees, fee growth and beneficiary collections. The three
paired checks reproduced 28 Developer bundles from frozen source and
independently verified 22 Architect ELFs. Removing a live fee quote or
substituting the applied rate in both copies of a current report failed
the pairing check before frozen-source replay.

| Profile | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Governed policy | `e34d59aa8282ede649d36fed4ca8f4d177f4c87ec5c2bc4bbd8bca3ea7cf724a` | `1e5124315160e9f4a651a84b565dceb0252f85ba574a89fc8e20bb7506023cdf` |
| In-pool treasury | `b9ed1d7311654468d47944afd0ceee45d1993c01467e343fb5fe480c82e2edaf` | `f23847722ccc23a3290d7b6b23605ad37ac784eb74c6685affa640ef0c9d9b3f` |
| Independent vault | `29b394c009b23a8c0e8d1fb6506a1f748b732c8b093410a6de781c5acc0c283b` | `406dc75bd71eb94f7a26e7b41dfabbaba61c9dd081a142303dedb846c1465007` |

#### Governed quotes in bounded route discovery

Governed concentrated pools enter the same bounded market graph as
constant-product and fixed-rate concentrated pools. The SDK binds the
full pool key and the confirmed tip in both the tick replay and policy
read. It uses the settlement planner to price the exact order and keeps
the price limit, tick root, pool and policy OutPoints, applied rate,
custody and successor accounting. A quote can report a debit below the
exact-input cap when the order reaches its price limit. The final
transaction carries the selected policy revision and dependencies.

The existing governed receipts settle one pool, including any matching
independent treasury writes. The router exposes that scope as a standalone
candidate. Mixed and split governed routes would require receipts that
bind and verify every leg under the same policy and custody obligations.
The SDK also fixes a route continuity bug. A multi-hop exact-input route
now rejects a partial fill on every hop, including the first.

The SDK changes use the existing grammar, compiler, artifact verifier,
entry ABI and package resolution. The paired evidence checker
independently reconciles routed amounts and protocol accrual with the
signed transaction.

The governed pool without a treasury quoted debit and payout pairs of
`[56, 52]`, `[28, 24]` and `[24, 18]`. The two treasury routes used
identical policies and signed order limits and produced the same
amounts and accrual in each case. The exact-input orders had a debit
cap of 100 units, and the exact-output order had a cap of 75.

| Treasury order | Applied rate (bps) | Asset debit | Asset payout | Protocol fee |
| --- | ---: | ---: | ---: | ---: |
| Initial exact input | 800 | 62 | 52 | 4 |
| Exact-output override | 900 | 28 | 24 | 2 |
| Updated exact input | 300 | 24 | 18 | 0 |

The independent vault added 1,479 signed bytes in each of the two
trades that accrued protocol fees. The zero-accrual trade added 37
bytes and left the vault unspent. Each independent-vault collection
used 449 fewer signed bytes and spent the treasury reserves directly.
The different write sets follow from the custody design. Both designs
use the same live fee policy reader and settlement planner.

Six runs on pinned CKB 0.207.0 and CKB SDK Rust v5.1.0 committed
18 routed swaps. Both assurance modes produced identical signed
trades and policy OutPoints within each profile. The three Developer
runs preserved each protocol ELF hash and the signed swap bytes from
the preceding live-policy fixtures. The paired checks replayed 28
Developer ProtocolBundles from frozen sources and independently
verified 22 Architect ELFs. The checker rejected an altered debit and
missing quote fields when each change was made to both copies of the
governed report.

| Profile | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Governed policy | `8c057f90ff34003c25d728bb5e74009ef73f2858957255f2fcb4d761fd590f9a` | `a9c04cce11d260fd52544fc93384fa8d33b0ff2938bc60a28dd16e6b4f7676ad` |
| In-pool treasury | `115dbcf9bc3874a94fcc6c31405245a22ffdbdd448fd6e3d76987032e088a45f` | `f2f18273022c37e48dd7ddc6719c9afcf5898d72fc916601f4126f89e7de2123` |
| Independent vault | `95c19d871afe2884d15bb0be99f6210d3ab90e20bc30dd23b9c84384c78f3537` | `f9b4230b8fbc8a9359e673df28cbd140b6d12d6b9c0395f0f011f09c441a36d6` |

[Route and fee policy APIs](../../../examples/finance_client/README.md) · [Pinned-node fixture](../../../examples/ckb-sdk-builder/README.md#governed-concentrated-fees)

#### Live concentrated extension routes

Single-swap route discovery joins the current fee policy, authenticated
ticks and extension custody at the same confirmed tip. The SDK reads the
vault and both physical reserves from the scoped Cell index. It checks
the exact pool and asset commitments, generated layouts, authority and
Reserve Locks. The quote retains the vault revision, three spent
OutPoints and exact verifier dependencies. The child route also binds
the declared result adapter and the deployed child's data hash.

The offer carries an explicit adjustment, the available funding and the
upfront debit cap. Pool price and amount bounds apply to the pool
transition. The signed debit cap applies to gross swap input plus any
extension charge, and a rebate can only draw from the sold asset's
current vault reserve. Discovery ranks by net spend after any rebate.
The builder preserves the existing wallet and Claim settlement layouts
and rechecks the observed custody and code Cells before signing.

The Type and child routes use the same SDK calculation and signing
inputs. The Type checks the adjustment within its Script group. The
child route checks the delegated result against the same adjustment
contract. The evidence checker reads the exact signed command, payer
funding and physical reserve transitions. It locates the reported
executables in the committed deployment transactions and matches their
OutPoints to the signed CellDeps. The existing compiler, grammar,
artifact verifier, ABI and package resolution cover this integration.

The Type and child fixtures signed the same limits and extension
commands for both funding sources. All five trades agree on pool debit,
payout, upfront debit and rebate. A later exact-output order spent six
units upfront and returned four from its prefunded extension reserve.

| Order | Pool debit | Payout | Upfront debit | Rebate |
| --- | ---: | ---: | ---: | ---: |
| Initial exact input | 62 | 52 | 67 | 0 |
| Exact-output override | 28 | 24 | 28 | 7 |
| Updated exact input | 24 | 18 | 24 | 0 |
| Exact input on asset A | 72 | 68 | 75 | 0 |
| Exact output on asset B | 6 | 5 | 6 | 4 |

The child adds 37 signed bytes per swap for its direct dependency.
Relative to the Type, it adds 104,420 to 146,466 cycles for wallet
funding and 71,252 to 162,548 cycles for Claim funding. The largest
child Claim transaction uses 8,041 bytes, and the highest measured
cycle count is 5,888,628. The fixture caps swaps at 8,192 bytes and
6,000,000 cycles. These costs measure the separate verifier and result
check under the same signed obligations.

Eight runs on pinned CKB 0.207.0 and CKB SDK Rust v5.1.0 committed
40 routed swaps. Within each funding and verifier profile, both
assurance modes produced the same ELF hashes, signed swaps, quote
amounts and custody bindings. Each run records its own reference
blocks. The paired checks replayed 68 Developer bundles from frozen
sources and independently verified 36 Architect ELFs. The checker
rejected two report changes made in both assurance modes. It matched
the child dependency against the deployment transactions and the
upfront debit against signed funding and custody movements.

| Funding and verifier | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Wallet, Type | `393ce79d4d3ca052e5f29bec120c2303100186748cdd432c6b9ff715d543ceca` | `666fb6f8aa3e7aaa5c1ff1b93ba499c35d5d2152383774515ad43acf255d28e6` |
| Wallet, child | `08194bc0277604ff2905f6fb3f53c7850e14a11debf413d4a9d696f5c61dd01c` | `7ca447d95c52b113e4708536af09bb723525af303338b3c9a273e54aa7e61a5c` |
| Claim, Type | `aa9384205ac7253c585af308c8da4a2f56987eeb5fa7c1c5d5fb5560fc61413c` | `2b44c21a9b09131d9bf2fb23fe823b338a4616574babda040ad0a7ee675116eb` |
| Claim, child | `da48420ba7e2f2e4ae37cb60b454a0032f8ba2314a71ee737d635f00d9d4c8bf` | `23b956d62fa05246f7676de0ded2b16fbf918d84afab1f988e97091a9bea22b9` |

[Live extension quote API](../../../examples/finance_client/README.md) · [Matched node commands](../../../examples/ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

#### Live ordered extension batch quotes

The SDK joins the current pool and authenticated tick opening to the
live fee policy and exact extension deployment at one confirmed tip.
It reads the funding Cells for both owners and resolves the backing and
ticket of a mixed Claim order. The quote derives the rate for each
amount mode and binds the transaction input order, fee policy,
extension executable and optional exact child. The signer rechecks the
same Cell bytes and dependencies against the confirmed tip.

The quote uses the existing ordered settlement planner for two wallets
and for a wallet and Claim in either order. It computes two successive
price and tick transitions and reports the vault balance immediately
after the first adjustment. The second adjustment uses that balance
for its sold asset. Each owner funds its own upfront debit. A Claim
purchase reduces the ticket and its backing and credits any rebate in
the separate payment Cell.

The paired evidence checker recovers the deployment OutPoints from
signed bootstrap transactions. It checks the live quote against the
actual signed inputs, tick root, policy revision, both commands, and
intermediate and final vault movements. The Type and child routes
use the same SDK quote and signatures. The child keeps its separate
executable, return-value check and dependency. The existing compiler,
grammar, artifact verification, ABI and package contracts support both
deployments.

Both architectures quoted the same vault movements for wallet and
mixed funding. The first batch proceeds from `[8, 0]` through
`[8, 5]` to `[1, 5]` in A and B units. In the second batch, the
5 B charge raises B backing from 5 to 10 before the 8 B rebate, leaving
`[1, 2]`. The mixed path also checks a full Claim redemption and a
continuing 11-unit Claim, each against its signed backing.

| Batch | Type cycles | Child cycles | Type signed bytes | Child signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Wallets, opposite directions | 8,110,773 | 8,187,036 | 9,794 | 9,831 |
| Wallets, ordered backing | 7,508,641 | 7,662,634 | 8,728 | 8,765 |
| Mixed, wallet first | 8,726,638 | 8,867,947 | 10,820 | 10,857 |
| Mixed, Claim first | 8,172,189 | 8,269,454 | 9,754 | 9,791 |

The child route adds one 37-byte dependency in each batch. The signed
amounts, limits, ownership and custody obligations match across both
architectures. The existing batch caps are 12 million cycles, 12,288
transaction bytes and 8,192 witness bytes.

Eight runs on pinned CKB 0.207.0 and CKB SDK Rust v5.1.0 committed
16 quoted batches and 32 trades. Both assurance modes produced the
same ELF hashes, signed batches and custody evidence within each
profile. Each node run records its own confirmed reference blocks.
The paired checks replayed 56 Developer bundles from frozen sources
and independently verified 36 Architect ELFs. The checker rejected an
altered intermediate vault balance and a substituted child dependency
when each change was made to both assurance reports.

| Funding and verifier | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Wallet, Type | `77d0b9f232f55bf34446a54c5aaacc189a60a2557e72c08ceb1e1586a9b86b16` | `7049e3c4c42b8edf65d8367d91a59eeff51dca301ba5ce5c5131b63ad2b5f044` |
| Wallet, child | `63ed838004b05463bce70c870c34719dd142e6c4af23db4f3dc03906bc5951d9` | `11d0c013e9d9621c97c7412d1566625749e57be3e43d94a5d31c78a518c58202` |
| Mixed, Type | `bce5e6f7a1864cc2ac00497faed35c59cb06062a4cb99cbee37eb96efb13f46b` | `749b44e96158078b6e51464f7ee5750f943a9c8846fefa9cea70f3b8291ab38f` |
| Mixed, child | `7469c887709bc33b2499552d4e3ead2598282e2e50cbaf2aa807e6250d51818c` | `c3c2ac03506901754fed636f2c14ecafbcf16066a00c28ea9801588c33ad0ed5` |

[Ordered quote API](../../../examples/finance_client/concentrated_pair_quotes.rs) · [Matched node fixtures](../../../examples/ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

### Concentrated protocol fee custody

The treasury version of the concentrated pool binds an exact live
TreasuryPolicy with an immutable beneficiary and an immutable share
of the realized swap fee. The governor updates only the rates and
policy revision. Both rate choices remain bounded by the pool's
immutable ceiling. LP fees are earned at the active range. Each
executed tick step sends the integer floor of its fee times the
protocol share to the sold asset's protocol inventory. The rest enters
LP inventory and Q64 growth. A signed receipt commits the applied
policy revision, rate and share.

The treasury uses the existing pool reserve Cells for custody. Trades
read one live policy dependency and update the already-consumed pool
state, with a separate liability for each asset. This avoids an extra
treasury write input on each trade. A collection consumes the current
pool state and reserves and uses the pool's exact receipt verifier.
The verifier checks a witness from the configured beneficiary through
the standard CKB signing Lock, and checks the actual payment Cells.
Pool principal, LP inventory and growth, extension balances, Claim
backing, idle surplus and authenticated tick state are preserved.
[Independent concentrated custody](#matched-concentrated-treasury-custody)
moves collection to its own reserve Cells and transfers the protocol share
on each fee-producing trade. The constant-product treasury also uses
dedicated reserves.

The signed comparison uses a 7,500-basis-point share. It reconciles the
price and asset movements with an independently implemented Rust quote
and separately checks the actual protocol and LP fee debits. The live
Position quote also authenticates both reserves with outstanding protocol
fees and calculates the position's claim from LP growth. The
beneficiary takes one unit of each asset, then claims the remaining
one unit of A and three units of B. The signing governor and the
authorized beneficiary are distinct. The node rejects the governor
as collector, a diverted payment, and a request beyond the remaining
liability.

| Committed case | Gross | Payout | LP fee | Protocol fee | Node cycles | Bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| B for A, initial 800 bps | 62 | 52 | 2 | 4 | 2,972,854 | 5,345 | 2,413 |
| A for B, exact-output 900 bps | 28 | 24 | 2 | 2 | 2,943,993 | 5,345 | 2,413 |
| B for A, updated 300 bps | 24 | 18 | 2 | 0 | 2,951,382 | 5,345 | 2,413 |
| Partial collection | — | 1 A and 1 B | — | — | 2,108,016 | 3,117 | 237 |
| Final collection | — | 1 A and 3 B | — | — | 2,098,965 | 3,117 | 237 |

This implementation exposed a general exact-read cache admission gap.
An optimized Action forwarded witness parameters and a Boolean
literal to a helper. It reused a dead parameter slot for the result
while the checker estimated frame occupancy from source IDs. The
existing independent decoder handled forwarding Locks. It now also
checks the Action's actual spills and reloads, literal ABI value,
relocated call, assertion branch and restored frame. The original
rejected program admits with identical ELF bytes. Cache generation
v345 refreshes the verified output. The treasury uses the existing
grammar, entry ABI and frozen package resolver.

Each assurance path committed 13 transactions and rejected six signed
candidates. The Developer path replayed ten ProtocolBundles from frozen
sources. The Architect path independently verified all seven deployed
ELFs. The governed LP-only profile also passed both assurance paths.
A paired check with the same altered payment in both reports fails
reconciliation against the actual signed predecessor and output Cells.

| Assurance | Treasury node report SHA-256 |
| --- | --- |
| Developer | `dd11666cd551338f43c6622d211ca8e1ecc2a0ec31dd9f6882dd84344c42b0ed` |
| Architect | `c31805faba4bc3de988be62c2b214245aad92e00d355b0d4f20327fe04e6b46d` |

[Policy](../../../examples/finance/concentrated-fee-policy/README.md#protocol-share-and-beneficiary) · [Paired node fixture](../../../examples/ckb-sdk-builder/README.md#concentrated-protocol-treasury) · [Cache forwarding contract](../../CELLSCRIPT_CHECKER_CACHE_FORWARDING.md)

### Matched concentrated treasury custody

The independent treasury appears in the pool's original transaction as
one Vault Type and two asset reserves. Its Type arguments bind the full
Pool Type hash. Every positive protocol allocation transfers the exact
sold-asset fee into the vault. The same position and receipt rules apply
to principal and LP growth in both deployments. The independent collection
spends the vault and its reserves and leaves the live pool available for
trading. A zero allocation leaves all three vault Cells unspent.

The comparison used the same pinned CKB, compiler, node application,
Asset and Reserve Scripts, Position verifier and fee-policy code. Both
deployments used the same two trader limits for exact-input and exact-output
orders, rate updates, beneficiary and 7,500-basis-point share. The paired
verifier compared resolved signed Cells and reconstructed the vault's
complete predecessor sequence. It compared price, tick, active liquidity,
principal, LP inventory and Q64 growth across the deployments. Each
deployment's tick roots commit its own Pool Type, so the comparison validates
the roots in each history and matches the crossed ticks between them.

| Signed case | In-pool cycles | Independent cycles | In-pool bytes | Independent bytes | In-pool input/output Cells | Independent input/output Cells |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Genesis | 1,846,555 | 2,005,957 | 2,723 | 4,070 | 3 / 6 | 3 / 9 |
| Initial 800 bps trade | 2,937,898 | 3,319,212 | 5,345 | 6,824 | 5 / 7 | 8 / 10 |
| Exact-output 900 bps trade | 2,968,356 | 3,277,229 | 5,345 | 6,824 | 5 / 7 | 8 / 10 |
| Updated 300 bps trade with zero protocol share | 2,959,976 | 2,987,504 | 5,345 | 5,382 | 5 / 7 | 5 / 7 |
| Partial collection | 2,096,413 | 1,933,309 | 3,117 | 2,668 | 4 / 7 | 4 / 6 |
| Final collection | 2,097,727 | 1,935,390 | 3,117 | 2,668 | 4 / 7 | 4 / 6 |

The two positive allocations each require three additional live inputs,
which add contention across trades and use 1,479 more signed bytes in
this fixture. Independent collection avoids replacement of the pool
Cell, uses 449 fewer signed bytes and saves 162,337 to 163,104 cycles.
Collections and positive allocations still contend for the vault. A
collection can overlap a zero-allocation trade or an LP-only operation
that does not consume it. The two-asset vault requires additional
occupied capacity at genesis.
These trade-offs follow from the choice of custody and remain meaningful
with either artifact assurance mode.

The first integrated compiler run produced 131,560-byte in-pool and
133,368-byte independent pool ELFs against a 131,072-byte budget.
Each profile's Action now owns its genesis authority checks, while
both entries reuse the exact same pool transition and reserve checks.
The independent entry requires the vault's exact Type contribution and
the vault checks its policy and origin. The resulting pool ELFs are
129,784 and 128,248 bytes and the independent vault adds a 50,848-byte
ELF. Both profiles use the current grammar, witness ABI, generated
fixed-field codecs and frozen package resolver. The compiler already
attempts literal specialization when inferred effects are preserved.
The first build still emitted both fee-policy branches in the shared
helper. Better selected-entry reachability for effectful helpers is a
compiler optimization opportunity. It needs the same independent verifier
coverage and unchanged Script requirements.

Each of the four treasury node runs committed 13 transactions and
rejected the same six signed candidates. Developer replay checked 10
bundles from frozen sources per custody model. Standalone Architect
verification checked seven in-pool and eight independent deployed ELFs
against their source closures. The governed LP-only control committed 11
and rejected three in each mode, replayed eight Developer bundles and
qualified seven Architect ELFs. The observed custody comparison covers
two typed assets and transaction capacity. The next section extends the comparison
to collection into backed Claims. Wallet-funded extension settlement has its own
[matched comparison](#matched-concentrated-extension-settlement).

The standalone vault passed `cellc check --frozen --all-targets`.
Source-only TypeScript generation produced identical ELF identity and
witness parameters in Developer and Architect modes. Both preserved
the lock. Its `--action verify` flag filters the generated API after
package compilation. The package ELF measured 50,512 bytes. A frozen
build with `--entry-action verify` reproduced the deployed 50,848-byte
ELF byte for byte with the same witness ABI. The source SDK generator
now accepts `--entry-action verify` and calls the same scoped compiler
entry. Both assurance modes generated the vault SDK with the deployed
ELF hash, interface hash, runtime ABI and witness contract. The
Developer SDK retained frozen-source assurance and the Architect SDK
carried a verified bundle identity. The lock stayed byte-identical.
The `--action` filter and named-artifact workflow keep their existing
behavior.

| Custody | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| In-pool | `d63713c5e8d773073acedda57f37b68b2159533377c6de31e8cab85ceda7a608` | `5c5e3e7b3a343facfa8e6adbbff7ba85efc4fc849d9b983ea51a609ee9c6f460` |
| Independent | `36edc17df647b03d5c3c4f7453738f2ce30ca9d73903f04c40273a41a975f6f5` | `677102750e9136ed997f58006d822d6a4e7a9910c1e16db72e20a1c1812c0f8e` |

[Vault package](../../../examples/finance/concentrated-fee-vault/README.md) ·
[Paired comparison command](../../../examples/ckb-sdk-builder/README.md#concentrated-protocol-treasury)

### Matched concentrated protocol fee Claims

The two deployments collect the same single- or two-asset fee amounts directly
into the existing typed-asset ClaimVault model. Each treasury reduces its
accounted liability and the corresponding physical reserve. Each receiving vault
increases its physical reserve and supply by the same amount and mints one equal
Claim to the signed policy beneficiary. The collector pins the exact Claim code.
The receiving vault authenticates the source reserve's sibling outpoint, Lock,
asset, capacity and exact decrease. The existing Asset Type enforces global
conservation. The transaction keeps ClaimVault/Reserve pairs together and places
all tickets after the pairs, so the Action witness for each output-only group has
a distinct coordinate. This layout uses the existing CKB group witness ABI.

Each lane collected `[1, 1]`, `[1, 0]` and `[0, 3]` from initial balances
`[2, 4]`. Five signed redemptions paid the same two assets back to the holder.
The partial B redemption left a live ticket for 2 and the final redemption
returned its storage capacity. Both vaults closed the run with zero outstanding
supply and reserve amounts. The node rejected the same six signed candidates,
including a diverted Claim, a governor's attempted collection and an excessive
collection. Claim Type checks supplied the first two rejection codes in both
models. In-pool and independent collection kept the LP inventory and tick roots
of their respective deployments intact. Independent collection left the live
Pool Cell and its two reserves available throughout.

| Signed case | In-pool cycles | Independent cycles | In-pool bytes | Independent bytes | Cells in / out, in-pool | Cells in / out, independent |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Genesis | 1,871,856 | 2,028,956 | 2,723 | 4,070 | 3 / 6 | 3 / 9 |
| Initial positive allocation | 2,977,612 | 3,324,669 | 5,382 | 6,861 | 5 / 7 | 8 / 10 |
| Exact-output positive allocation | 2,940,622 | 3,349,151 | 5,382 | 6,861 | 5 / 7 | 8 / 10 |
| Two-asset Claim collection | 2,865,892 | 2,646,524 | 4,794 | 4,345 | 8 / 11 | 8 / 10 |
| A-only Claim collection | 2,456,915 | 2,255,460 | 3,740 | 3,291 | 6 / 8 | 6 / 7 |
| B-only Claim collection | 2,442,279 | 2,256,273 | 3,740 | 3,291 | 6 / 8 | 6 / 7 |
| Partial B redemption | 1,844,511 | 1,848,845 | 2,053 | 2,090 | 4 / 5 | 4 / 5 |

Independent custody trades three extra live inputs and 1,479 signed bytes on
positive allocations for a separate collection path. Each collection costs 449
fewer signed bytes and 186,006 to 219,368 fewer cycles in this fixture. Each
model places the same constraints on the beneficiary, claims and assets. The
37-byte independent redemption overhead comes from the fixture's additional
vault code CellDep. Redemption uses the same Claim executable in both models.

An empty Claim vault still creates a typed zero-amount reserve. The Asset Type
requires a live input group for that creation. Each opening co-spends and
returns the same signed wallet asset Cell, with its data and capacity intact.
The SDK omits the deployed Claim code CellDep at pool genesis because genesis
executes no Claim group. This restores the independent genesis to 4,070 bytes
under the existing 4,096-byte fixture limit. Explicit per-operation code CellDep
selection can remove unused dependencies from later wallet and redemption
transactions too. The constructor must still retain every policy, data and code
dependency required by its selected scripts. These findings concern transaction
construction. The existing grammar, fixed-layout ABI, code generator, checker
and frozen package lock admitted the selected Actions without changes to those
components or their limits.

Each of the four Claim runs committed 22 transactions and rejected six. Each
Developer lane replayed 18 exact bundles from frozen sources, with no independent
artifact receipts in the transaction path. The Architect's separate production
check verified eight in-pool and nine independent ELFs against their verified
source closures. The comparison reconstructs the Claim and reserve lineage from
signed Cells and matches pool and LP economics across both custody models.
Both cash custody lanes also passed the Developer and Architect comparison on
the same compiler. The three touched packages passed `cellc check --frozen
--all-targets` with byte-identical locks. The two generated TypeScript SDKs for
`verify_reserve_deposit` matched the deployed ELF, interface hash, runtime ABI,
three-word witness and fixed Cell codec contract. Both SDK test suites passed.
The shared Claim ELF was 102,392 bytes and had CKB data hash
`f991a82ef30413668aaa29625739050f7c087ebd021af42d52aecd0a472b735c`.

| Custody | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| In-pool | `ce33698004c224c9c4ef19c36a66c338f17a26545dfaa6455bf71d3a4ed22e7e` | `1263de99bac30fd5bb788e9e3f19614c30ac2451507e3c6229b7e0488e826eef` |
| Independent | `c8a72c83554c61346b185e827887947c227741c12b0384a40686a29f37076335` | `edebc56dc9fec55ff5880f1510229d9d1c03b652f5804d5226f945ff6ca2df29` |

[Reproduction commands](../../../examples/ckb-sdk-builder/README.md#concentrated-protocol-fee-claims)

### Matched concentrated extension settlement

The extension-enabled pool creates one separate vault bound to its original
Pool Type, reserve assets, network and exact settlement deployment. The vault
uses a standard signing Lock distinct from the fee governor and protocol
beneficiary. The extension authority prefunds both reserve assets and co-signs
each adjustment with the trader. Its custody rules are shared
between both routes. The Type evaluates the bounded quote directly. The child
returns the same fixed quote over CKB-VM, and the vault checks its exact ELF,
dependency coordinate, result width and equality to the observed settlement.
The standard swap receipt continues to authenticate the curve, tick crossings,
LP growth and treasury accounting in both deployments.

| Signed trade | Curve gross | Trader upfront | LP fee | Protocol fee | Extension vault change | Bought asset |
| --- | ---: | ---: | ---: | ---: | --- | ---: |
| B exact input, charge | 62 | 67 | 2 | 4 | +5 B | 52 |
| A exact output, rebate | 28 | 28 | 2 | 2 | −7 A | 24 |
| B exact input, zero adjustment | 24 | 24 | 2 | 0 | 0 | 18 |
| A exact input, charge | 72 | 75 | 2 | 1 | +3 A | 68 |
| B exact output, rebate | 6 | 6 | 1 | 0 | −4 B | 5 |

The authority prefunds `[8, 40]` and withdraws `[4, 41]` without moving
the pool or any protocol reserve. The separate protocol beneficiary collects
`[1, 1]` and `[2, 3]` while the empty extension vault stays live. The node
rejects the same ten signed cases in each lane. The extension cases cover a
low aggregate debit cap, an excessive charge that otherwise balances, an
unfunded rebate and a noncanonical zero. The other cases cover fee governance,
stale or missing fee policy and beneficiary collection.

| Signed case | Type cycles | Child cycles | Type bytes | Child bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| B exact input, charge | 5,091,879 | 5,233,556 | 6,833 | 6,870 | 2,598 |
| A exact output, rebate | 5,121,439 | 5,197,820 | 6,833 | 6,870 | 2,598 |
| B exact input, zero adjustment | 5,076,728 | 5,252,256 | 6,833 | 6,870 | 2,598 |
| A exact input, charge | 5,084,764 | 5,273,477 | 6,833 | 6,870 | 2,598 |
| B exact output, rebate | 4,605,165 | 4,719,760 | 5,767 | 5,804 | 1,532 |

Both routes use eight inputs and ten outputs for a trade and preserve identical
curve limits, purchased assets, wallet refunds, reserves, LP inventory and
fee growth. Each root is scoped to its own Pool Type. The child adds one
37-byte code dependency and 76,381 to 188,713 cycles per trade. It allows
separate admission of the fixed 25-byte result producer. The Type performs
the calculation in the existing vault state transition and needs no additional
code dependency. The child producer is 9,184 bytes. The vault ELFs are
60,752 bytes for the Type and 56,608 bytes for the child consumer. Both pool
ELFs are 127,848 bytes under the same 128 KiB ceiling. Both genesis
transactions remain within the 4,096-byte fixture limit.

The executable pool's lock carries 34 dependency records across its default
and dev graphs. The dev environment selects 17 runtime dependencies.
Frozen-interface compilation was counting the entire lock against the
32-package closure ceiling. It now applies the package ceiling when walking
the selected runtime graph, including the root in the same ceiling. The
lockfile byte limit, graph schema validation, per-file and source-tree limits,
and exact ownership and source checks still run. Regression tests exercise
both assurance modes with a larger combined lock and with a closure over
the real package limit. The application uses the existing source grammar,
fixed-value ABI, callback verification and frozen dependency identities.

Each of the four runs committed 18 signed transactions and rejected ten.
The comparison replayed 15 Developer bundles per route from frozen sources.
Standalone Architect checks verified eight Type-route ELFs and nine
child-route ELFs in production mode with source checks. Frozen all-target
checks and generated TypeScript SDK tests passed for both vault entries.
The generated SDKs matched each deployed ELF, interface, runtime ABI and
witness contract, and the lock bytes stayed identical.

| Extension route | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Type | `b74a222bcfe2f4153072874d411ca64b37976fa4375ba6a36e8e19aebe3bb310` | `821b2facf4c82f860491e9a0ed27efddaaabe2b51aa3dc661d378e648965e38c` |
| Child | `c776cc12710da9bf2f89524afa29f957ce188487e37937810f3ee318c85149b5` | `8d5c7a03d28ba131f03aa67996a1f0e8b6241640cf49259f19b27f8ef28683cb` |

[Matched node commands](../../../examples/ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

Adding the extension package also changed the emitted swap code identity in
the previously qualified protocol fee Claim fixture. CKB orders Type groups
by Script hash. In the new in-pool deployment the swap receipt therefore
reports a diverted claimant before the Claim Type runs. Both exact Types
enforce the same holder binding. The paired regression now checks the actual
error code and exact deployed verifier hash against the two participating
Types and preserves the original Claim receipt checks.

### Claim-funded concentrated extension settlement

The opt-in Claim and receipt entries pay the signed upfront debit from a
live Claim reserve. The curve receives its gross input. The extension
vault receives the charge or pays a prefunded rebate directly to the
signing Claim holder in the sold asset. The rebate stays separate from the
remaining Claim and its backing. Redeeming the whole ticket returns its
exact capacity. Both the Type and child deployments apply the same
signed price, amount, fee, debit and custody requirements.

| Signed trade | Curve gross | Claim debit | Closing Claim | Rebate paid | Type cycles | Child cycles | Type bytes | Child bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| B exact input, charge | 62 | 67 | 83 | 0 | 5,660,617 | 5,747,974 | 7,903 | 7,940 |
| A exact output, rebate | 28 | 28 | 75 | 7 | 5,648,144 | 5,769,632 | 8,004 | 8,041 |
| B exact input, zero adjustment | 24 | 24 | 59 | 0 | 5,662,110 | 5,779,330 | 7,903 | 7,940 |
| A exact input, charge | 72 | 75 | 0 | 0 | 5,660,692 | 5,775,535 | 7,802 | 7,839 |
| B exact output, rebate | 6 | 6 | 53 | 4 | 5,136,176 | 5,250,803 | 6,938 | 6,975 |

Both routes use ten inputs and thirteen outputs for the same trade. The
child adds a 37-byte dependency and 87,357 to 121,488 cycles. Its fixed
25-byte result has an independently admitted producer and the vault still
checks custody and verifies its result against the actual transition.
The Type performs the calculation within the existing vault. Each
deployment stays within 6 million cycles and 8,192 signed bytes per swap.

The paired runs include exact and fully redeemed Claims, both directions
and amount modes, extension funding and withdrawal, and independent
protocol collection. The rejection coverage checks the debit cap, excessive
charge, rebate backing, zero encoding, rebate recipient, current governor
policy and protocol beneficiary.

The shared settlement helper chooses between a field projection and zero
before placing the result in a fixed tuple. The backend's first provenance
pass already avoided values with more than one definition. Its follow-up
pass could still replace the merged value with a field read from one
branch. Both passes now apply the same single-definition rule. The runtime
regression checks both branches with inlining disabled and with unoptimized
lowering, and validates each artifact using the standalone checker. The
compiler cache generation advances so rebuilt contracts use the corrected
emission. Both deployments use the existing source grammar, tuple ABI and
frozen package resolver.

Each pinned-node run committed 23 transactions and recorded 11 matching
Script rejections. For each architecture the paired check established
identical signed node execution under Developer and Architect assurance.
It replayed 19 Developer bundles from their frozen sources. The standalone
production checker verified all nine Type-route and all ten child-route
Architect ELFs with their source bindings.

| Extension route | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Type | `98165300ee7f49ee6ca2dbf5099615d551406ab0986599a35afc3512a3ab33a6` | `adc85de40c0320a50c2e61793400450129f8489a53a75bf49131e30937b189b8` |
| Child | `926fde18978177236281c39f6e486cd3afdc8e0bffe9cda3ef9ff787c35322c9` | `5665ee1e2be2f6e7aea14c40e6f8ac1652c760e54f8625c63fe320109481ff0a` |

[Claim and rebate settlement layout](../../../examples/finance/concentrated-extension/README.md#claim-funded-swaps) ·
[Node comparison procedure](../../../examples/ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

### Ordered two-owner concentrated extension settlement

One pool and one extension vault settle two signed orders with distinct
wallets. The receipt starts the second curve trade from the first trade's
authenticated tick state and applies a separately selected rate from the
current treasury policy. The wallets independently fund their signed
upfront debits. The continuing pool holds the curve gross and partitions
fee growth between LP inventory and protocol custody. The extension vault
tracks only the additional charges and rebates and preserves custody at
each position in the order.

The first batch applies a charge and rebate to different sold assets.
The second batch puts a 5 B charge ahead of an 8 B rebate while the vault
opens with 5 B. Both routes require sufficient backing when the rebate
is applied. The signed rejection case keeps the same net vault settlement
and reconciles both wallet balances after reversing the adjustments.
It attempts the rebate while the vault still holds only 5 B.

The Type computes the ordered pair quote within the existing custody
transition. The child returns the same two closing balances and both
orders' upfront debits and rebates, in a 49-byte result. The vault checks
the fixed result against the actual successor reserves and signed wallet
settlement. Both routes use the same state transitions, signing groups,
fee policy, and per-order amount and price limits.

| Batch and order | Sold asset | Curve gross | Upfront debit | Paid output | LP fee | Protocol fee | Extension adjustment |
| --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| Opposite directions, first | B | 62 | 67 | 52 | 2 | 4 | 5 B charge |
| Opposite directions, second | A | 28 | 28 | 24 | 2 | 2 | 7 A rebate |
| Ordered backing, first | B | 24 | 29 | 18 | 2 | 0 | 5 B charge |
| Ordered backing, second | B | 7 | 7 | 5 | 1 | 0 | 8 B rebate |

The vault opens with A and B balances of `[8, 0]`, advances to
`[1, 5]` and closes the second batch at `[1, 2]`. Its signing
authority withdraws the remainder. The separate protocol beneficiary
collects `[2, 4]` from the pool.

| Batch | Type cycles | Child cycles | Type bytes | Child bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Opposite directions | 8,052,795 | 8,179,573 | 9,794 | 9,831 | 4,991 |
| Ordered backing | 7,508,781 | 7,619,591 | 8,728 | 8,765 | 3,925 |

Both batches use eleven inputs and twelve outputs. The Type route saves a
37-byte code dependency and 110,810 to 126,778 cycles per batch. The Type
vault ELF is 69,728 bytes. The child route uses a 61,904-byte vault ELF and
a separately admitted 13,272-byte quote ELF. The fixture bounds apply
equally at 12 million cycles, 12,288 transaction bytes and 8,192 witness
bytes per batch. Resolved inputs occupy 2,677 CKB and outputs occupy
2,907 CKB in either route. Each batch pays a network fee of 100,000,000
shannons.

The shared authoring package exports the canonical witness limits as constants.
The front end already resolved imported constants for witness bounds.
Executable expression lowering now also resolves them in the defining module,
including aliases to private constants in that module. The regression uses
the same import both as a witness bound and as an ordinary value. The
artifact cache generation advances. This application uses the existing
grammar, packed ABI, package resolution and artifact assurance profiles.

The older unified observation receipt reproduced an independent
lowering-record budget failure at 4,325,635 bytes on the preceding
revision. The expanded swap receipt reached 4,509,366 bytes. The
checker now supports an indexed table for each repeated block owner,
frame size and outgoing-argument size. It restores the exact fields
before checking the machine code and retains the 4 MiB record limit.
The unified receipt now builds with a 4,096,300-byte record. Tests
check canonical round trips, the expanded name bound, and mutations of
the scope table, restored frame and ELF byte binding. The complete
price-observation fixture passed alongside the split and unified receipt
deployments.

One disposable node run selected a mining template whose parent lagged
behind its chain tip during cellbase funding. The returned block became
an uncle. The shared devnet driver now checks the template parent and
observes the mined block on the main chain before using it for another
block or a funding source. Both regular and fixed-interval mining use
this check.

Each of the four pinned-node runs committed 16 transactions and rejected
six signed candidates. The rejections cover an insufficient debit cap,
the wrong second-order rate, a diverted payment, an early rebate, a
governor change and collection above the outstanding protocol balance.
Each architecture reproduced the same signed execution under Developer
and Architect assurance. The paired qualification replayed 12 Developer
bundles per route from frozen source, and the standalone production
checker verified eight Type-route and nine child-route Architect ELFs
with their source bindings.

| Extension route | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Type | `0e9015641afedc0911e658ee3c9e13f4ccfcdf82f320998408ea8769d028be26` | `70ecc5f1d0b9151deb32dc1b14b7f59e67e85110ef4d98835b79d2718bcc5fc6` |
| Child | `6faa7664080c3d08d5be27e89433261f764890db717791e0846a7b3670ff47ff` | `5b151bedb08c930929231e5194b7e64bfdd56455ef6023fa1869243a25d87d25` |

[Two-owner contract](../../../examples/finance/concentrated-extension/README.md#two-owner-ordered-swaps) ·
[Matched acceptance commands](../../../examples/ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

### Ordered mixed Claim and wallet extension settlement

A Claim holder and a distinct wallet owner settle two signed orders against
one concentrated pool and one extension vault. The receipt selects which
order uses the Claim. Both orders use the existing tick-step checker,
the current treasury policy and their own signed rate and debit limits.
The first order carries its authenticated tick root, price, active
liquidity and fee growth into the second order. The continuing pool and
reserves reflect both orders and one revision.

The Claim vault and ticket lose the curve gross plus any charge. The
holder receives the purchased asset and a separate rebate from the
extension vault. The wallet pays its own upfront debit before applying
its rebate. The two extension reserves settle each adjustment in order.
The Claim code checks that actual pool reserves reconcile to both
payments and that the ticket's residual or capacity returns to its
holder. Both extension deployments bind the same limits, payout Cells
and reserve continuation. They differ in where the exact packed quote
is computed.

The wallet-first batch charges the wallet 5 B on top of its 62 B
curve spend. The Claim holder redeems a 28 A ticket, receives 24 B,
and receives a separate 7 A rebate. The ticket capacity returns to the
holder. In the Claim-first batch, the holder debits 29 B from a 40 B
ticket and receives 18 A. The 5 B charge supplies enough backing for the
wallet's later 8 B rebate. The live ticket and backing both close at
11 B. The extension reserves progress from `[8, 0]` to `[1, 5]` and
close at `[1, 2]`.

| Order | Type cycles | Child cycles | Type signed bytes | Child signed bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Wallet first | 8,640,286 | 8,726,036 | 10,820 | 10,857 | 5,159 |
| Claim first | 8,078,315 | 8,190,266 | 9,754 | 9,791 | 4,093 |

Both batches spend twelve inputs and create fifteen outputs. Each route
committed twenty transactions and rejected six signed candidates under
each assurance mode. The candidates cover the Claim's debit cap, a
diverted rebate, a mismatched second rate, an early rebate, a governor
change and excess protocol collection.

Each Developer run used the default assurance mode and replayed 16
bundles from frozen sources. The standalone production checker verified
nine Type-route and ten child-route Architect ELFs with their source
bindings. Developer and Architect reproduced the same signed execution
within each route. Across routes, the comparison reconciled the real
wallet and Claim payments, remaining backing, LP growth and protocol
custody. Both routes passed common limits of 12 million cycles, 12,288
transaction bytes and 8,192 witness bytes per batch.

| Extension route | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Type | `dc7ec671f822cb82bec74d386caff85c646272f57ef760cc72b47123a71c8dd9` | `db4991197dd7f7f06a9feea8a3f6d27cdc0f8c0b5b01ff09c8398f284bf6dc74` |
| Child | `72337d02ba58c81baa868d5eb7efcbe93ad680b50a9c7dd18ba4ed9eb1c10faa` | `2f5938151a6136f348d339adca04e6bb5870cbf0846be524acbd538a0bb5f0ae` |

The shared curve helper preserves the existing eight-step limit per
order and the same crossing, nearest-boundary and end-of-order checks.
The receipt that changes both a pool and a position uses the same
helper. Its standalone build remains within the 4 MiB lowering-record
limit. The mixed receipt uses the existing fixed record calls, signed
trailing proof and 49-byte child result ABI.

The earlier Type-route wallet pair still commits both batches with
the same signed sizes and settlement. Its swap receipt ELF grew from
181,656 to 190,048 bytes in this revision. The two batches used
37,018 and 30,054 additional cycles, respectively. The shared checker
lets both funding layouts use the same tick and amount validation
with that measured cost on the earlier path. The existing split and
unified price-observation regression and the single Claim-funded
extension child lane also passed.

The SDK had used the presence of a range-swap layout to select the
deployment commitment that includes the funding receipt code. The
selected mixed entry produces only the ordinary receipt layout. Tick
history now retains the deployment identity while allowing an absent
range receipt layout. A transaction that uses a range receipt still
requires its exact layout.
The mix requires no grammar, package resolution or lockfile changes.

[Mixed settlement layout](../../../examples/finance/concentrated-extension/README.md#ordered-claim-and-wallet-swaps) ·
[Matched acceptance commands](../../../examples/ckb-sdk-builder/README.md#concentrated-extension-fee-settlement)

### Ordered settlement for four signing wallets

The bounded ledger accepts four wallets and eight operations against
one fixed-fee pool. The pinned CKB fixture combines three curve trades,
three payments, a positive-credit forfeiture and a donation to active
liquidity. Two wallets start with both asset balances at zero. The
first trade acquires 20 A and pays 12 A to the second wallet. That
wallet buys 7 B, pays 5 B to the third wallet and donates 1 B. The
third wallet uses the received B to buy 3 A. It pays 1 A to the
fourth wallet, which forfeits that credit to the pool's idle surplus.

The receipt rederives each swap's fill and checks the declared fee,
principal, and reserve updates. Each wallet signs the same trailing
transcript, and each balance is bound to that wallet's actual A and B
Cells. The pool and both reserves have one live predecessor and one
successor. The separate node qualification reconstructs the wallet and
reserve postings from the signed tape and the existing Cells.

The full transaction used 9,005,897 cycles, 8,971 signed bytes and
4,662 witness bytes, with twelve inputs and thirteen outputs. Each
assurance run committed seven transactions and rejected four signed
candidates. The rejections covered spending future credit, diverting
a payment, inventing an opening balance and forfeiting more than the
realised credit.

The paired qualification reproduced the same signed execution in
both assurance modes. The default Developer run replayed four
bundles from frozen sources. The standalone production checker
verified seven Architect ELFs and their source bindings.

The indexed ledger reproduced two general toolchain defects. Lowering
required a literal index for projected writes to a local fixed array.
Code generation could read a named fixed record array but lost its
elements when constructing a local array. The compiler now uses the
resolved record layout for value construction and admits runtime
index assignment with the existing bounds error. It rebuilds the
local aggregate with the selected element replaced. Fixed-record array
arguments use a pointer and exact length in retained private calls.
The checker binds the caller's readable extent and the independent
result buffer. The simulator applies the same local update and bounds
rule. No package or lockfile format changes were needed.

This profile covers ordered wallet postings within one fixed-fee pool.

[Ordered transcript and Cell roles](../../../examples/finance/concentrated-swap/README.md#four-owner-ordered-settlement) ·
[Paired node commands](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Ordered wallet settlement across concentrated pools

One signed transcript links an A/B pool and a B/C pool. The first
wallet buys B in the first pool and pays B to the second wallet,
which spends it in the second pool. A payment of C funds the third
wallet's reverse trade, whose B proceeds fund the fourth wallet's
forfeiture to the first pool. A final donation credits active
liquidity in the second pool. Two wallets start with no assets.
Every debit uses the balance at that point in the transcript. The
transaction produces one state successor and one pair of reserve
successors per pool and a separate settlement for every owner and
asset. Tick recovery replays each pool from its own predecessor.

The two deployed architectures share the wallet ledger, order limits,
peer identities and custody requirements. Each partitioned receipt
verifies the curve transition for its own pool, with every participating
receipt required in the transaction. In the complete-replay architecture
each receipt also verifies the other pool's curve. The distinction is
where the same curve work executes. The independent comparison follows
the signed live inputs, reconstructs the opening, intermediate and
closing postings, and compares the resulting monetary state.

The signed settlement has 19 inputs, 21 outputs and three curve
trades. Each of the four pinned-node runs committed twelve
transactions and rejected three signed candidates. For each
architecture the Developer and Architect settlements had identical
serialized hashes and cycles. The rejected candidates moved a
payment before its funding trade, changed a peer receipt's owner
or changed a peer order's closing tick.

| Receipt architecture | Settlement cycles | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Partitioned curve verification | 10,745,072 | 11,924 | 5,062 |
| Complete replay by each receipt | 11,891,282 | 11,924 | 5,062 |

Partitioned curve verification used 9.64% fewer cycles in this
fixture. The node recovered identical prices, ticks, principal,
fees, surplus and four wallet balances after both transactions.

The paired gate reproduced seven Developer bundles per architecture
from frozen sources and performed standalone production and source
verification on all seven deployed Architect ELFs per architecture.
The settlement admitted the same thirteen authored Script groups in
each mode. Developer used compiled-source admissions. Architect
required independent artifact receipts.

The multi-pool package exposed three toolchain limits. A large package
with nominal imports could exhaust the callable evidence catalogue on
unselected private functions. The compiler now retains the selected
executable signatures, required generic templates, public surface and
nominal bindings within the existing bound. Fixed-array reads now accept
computed unsigned indices in immutable local arrays and use the same
bounds check as other runtime indices. The artifact checker now resolves
an instruction-free constant branch to its taken successor and still
requires its branch marker to bind that exact address. The grammar,
package resolver and lockfile formats need no changes for this profile.

The later [signed Position batch](#signed-claim-wallet-and-position-settlement)
adds authenticated funding updates to this ledger.

[Multi-pool transcript and roles](../../../examples/finance/concentrated-swap/README.md#multi-pool-ordered-settlement) ·
[Paired node commands](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Claim-backed credit in the multi-pool ledger

The new Claim deployment verifies a redemption in the same transaction
as the wallet and pool updates. The shared CellScript package decodes
one versioned ledger for the Claim and swap verifiers. Each Claim
binds its real ticket, vault, reserve and holder. The vault verifies
the final backing and ticket, the wallet postings, and the pool reserve
deltas. Each swap receipt checks the same wallet history and pins the
Claim deployment. Partitioned verification checks one curve per
receipt. Complete replay also checks the peer curves.

The signed fixture starts the first wallet with zero underlying
assets. It releases the full 22 A from its first Claim and swaps that
A for 20 B. It releases 2 B from a second Claim and pays 21 B to the
next wallet, which trades in the B/C pool. The final ticket and vault
both retain 8 B. The first ticket's capacity returns to its holder.
The transaction has 25 inputs, 27 outputs and eight operations.

| Receipt architecture | Settlement cycles | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Partitioned curve verification | 14,150,534 | 13,963 | 5,310 |
| Complete replay by each receipt | 15,276,039 | 13,963 | 5,310 |

The partitioned receipt used 7.37% fewer cycles. Each of the four
pinned-node runs committed sixteen transactions and rejected four
signed candidates. On each architecture the Developer and Architect
settlements had identical signed hashes. The node rejected a wallet
debit before its funding redemption, a changed peer receipt statement,
a changed closing curve and an increased residual ticket. The paired
gate replayed eleven Developer bundles from frozen sources and verified
all eight deployed Architect ELFs and sources per architecture. Both
modes admitted the same twenty-one authored Script groups.

The shared package uses ordinary imports and the existing language and
package resolution rules.

[Claim custody and capacity](../../../examples/finance/claims/README.md#claim-redemption-in-a-concentrated-batch) ·
[Transcript and transaction layout](../../../examples/finance/concentrated-swap/README.md#claim-redemption-in-the-multi-pool-ledger)

### Wide arithmetic argument staging

The whole-swap comparison stages a signed quotient and remainder and
checks their exact arithmetic relation. The restored fixture exposed a
general C256 call ABI defect. A later schema field's size check could
overwrite registers that already held earlier operand pointers. The
backend now stages those pointers in separate frame slots before
loading the helper's argument registers. The same mechanism covers
product and sum-of-products requirements. The independent checker
continues to require a readable 16-byte span for each operand.

### Reusable fee deployment build

The offline example now prepares and freezes the same Pool Lock used by the
signed fixtures. It binds one explicit `fee_pool` Lock artifact to a frozen
FeeState and holding Lock. The child route additionally binds the verified
callback and its absolute CellDep index. The example exports checked code,
source contexts and a manifest of the bound identities. It checks all fee
programs against the target chain and requires the FeeState, holding Lock
and callback to come from one frozen package. The ProtocolState Type and
vault Lock share a second frozen package. [Deployment command](../../../examples/ckb-sdk-builder/README.md#build-a-governed-fee-deployment)

Independent builds of the same route initially produced identical ELFs with
different lock and context digests. The package writer emitted ordinary
`HashMap` entries in process-dependent order. Since the lock binds exact
manifest bytes, this changed the root digest and the digest of the treasury
dependency. The writer now emits stable key order for runtime, test and
build dependencies and package metadata. This uses the current lock format
and manifest API. Existing lock validation still checks the exact stored
manifest bytes. [Manifest writer](../../../src/package/mod.rs)

Two child-route exports to separate directories now match byte for byte
across all 38 manifest, lock, ELF, frozen-context and deployment-record
files compared. A named `cellc build --frozen --production` reproduces the
exported Pool Lock ELF and preserves the lock bytes. Each of the 19 ELFs
across both routes passes `cellc verify-artifact --production --verify-sources`.
The child build contains 10 ELFs and uses CellDep index 9 in this check.
The State Type build contains 9 ELFs. The deployment tests reject a child
policy supplied to the State Type route, an artifact from a different
chain, and a policy from a different frozen source snapshot. The governed
fees, token treasury and native treasury fixtures still agree across both
routes on the same signed balances, limits and custody transitions.

### Governed protocol fees on the pinned node

The `fee-treasury` lane deploys the child and State Type fee routes under
one pinned CKB node and uses separately anchored pools with the same
economic inputs. The fee profiles share the deployed asset and LP code
identities, the beneficiary and governor roles, the slippage bounds and
the native vault capacity rule. The lane constructs and signs each
financial transaction through ProtocolBundle and the upstream SDK.
It checks node admission and block inclusion, then reads back the actual
reserve, vault, LP, wallet and beneficiary Cells.
[Reproduction command](../../../examples/ckb-sdk-builder/README.md#governed-protocol-fees-on-the-pinned-node)

The test uses CKB 0.207.0 at `f7fa4436737756f97a24e254f22c13a36316ecea`
and `ckb_integration_test` genesis
`0xb1308c5915db1ae2ed1511f83daf95224bbdef11e226d7054b5720b9efee90d5`.
The sibling SDK checkout reports version 5.1.0. Its compiled `src/` matches
the v5.1.0 tag after applying the repository's Rust formatter to the tag.
[Node pin](../../../scripts/ckb_acceptance_pin.json)

The node program loader now reads the development environment through
typed package metadata and checks the chain ID and genesis hash. It had
required that the environment table occupy the end of the manifest, which
rejected the deployment builder's valid machine-written layout. It keeps
an already matching environment byte-for-byte and uses the existing lock
and freeze path. The financial scripts, grammar and ABI remain the same.

Each route confirms 11 financial transactions on the private node. The
signed negative cases reach the actual node verifiers. An otherwise valid
swap priced at an unauthorized rate is rejected by the Pool Lock in the
child route and by FeeState in the State Type route. Both routes reject
an attempted beneficiary rate update, a governor collection, an underfunded
native vault and a payout one shannon above the liability reduction.

Both routes mint and redeem 2,432,696 LP units and preserve the remaining
158,113,883 LP supply. Final pool reserves are 50,705,113,417 shannons and
493,337 tokens. The beneficiary receives 5,423,171 shannons and 45 tokens
in two confirmed transactions. The pool and FeeState remain at their
original OutPoints through collection, and the empty treasury retains
54,900,000,001 shannons of capacity.

| Confirmed swap | Child preflight cycles | State Type preflight cycles |
| --- | ---: | ---: |
| CKB-for-token exact input | 3,459,961 | 3,304,316 |
| Token-for-CKB exact input | 3,458,307 | 3,319,565 |
| CKB-for-token exact output | 3,449,403 | 3,319,573 |
| Token-for-CKB exact output | 3,472,238 | 3,310,083 |

Each swap uses 413 witness bytes. The State Type swaps use 3,945
serialized bytes, saving 37 bytes and 129,830–162,155 preflight cycles.
That byte difference is one callback CellDep. The fixture also leaves the
callback CellDep in child-route liquidity and collection transactions,
where their scripts do not execute it.

The final `finance-node-report.json` records financial transactions at
blocks 201–231 and 424–454 and ten Script rejections across the two routes.
Its SHA-256 is `63bfcb50d555c76995f1f0cc45e19381832728038822b36c367a7c2587f082ee`.
The existing fixed-fee native-pool node lane also passes with the shared
loader and transaction helpers.

The mixed-pair node lane covers both native and token protocol vaults.
The token-only pair has its own signed CKB-VM fixture.

### Live governed fee claims

The fee claim SDK recovers the current pool and admitted treasury through
the scoped Cell index. Compiler-generated layouts decode the pool and
treasury Cells. The reader binds the full Type and Lock Scripts, network,
ordered assets, beneficiary or authority, and share or adjustment limits.
It finds the two vaults at the next output positions of the state
transaction and verifies both creation blocks and balances. This selects
the actual siblings even when another Cell uses the same vault Lock.
The native balance equals shannons above occupied capacity. The typed
balance is denominated in the admitted asset.

The protocol collection builder uses the indexed balances for both
payouts. It checks the full claimant Lock and the remaining balances
before spending, then verifies the indexed successors against the
confirmed outputs. The extension builder checks charges and rebates
against the actual sold-asset vault, admitted caps and signed aggregate
wallet debit before creating its existing witness. Its full withdrawal
settles only the extension's own liability. The protocol claim and its
three OutPoints are read again after the withdrawal.

The SDK rejects a non-sibling vault and a one-shannon native backing
deficit in the index fixture. It also rejects the wrong claimant, an
overdraw, a charge beyond policy, an unfunded rebate and a charge above
the signed wallet cap. Before submission the builders recheck the
canonical tip and exact live Cells. The original quote is stale after
the committed collection or withdrawal. The signed node rejection
fixtures still exercise the deployed verifiers.
[Fee claim SDK](../../../examples/finance_client/fee_claims.rs) · [Node commands](../../../examples/ckb-sdk-builder/README.md#governed-protocol-fees-on-the-pinned-node)

| Confirmed collection | Indexed opening balance (shannons, tokens) | Paid (shannons, tokens) | Indexed closing balance (shannons, tokens) |
| --- | --- | --- | --- |
| Protocol partial | 5,423,171 / 45 | 10,000 / 1 | 5,413,171 / 44 |
| Protocol final | 5,413,171 / 44 | 5,413,171 / 44 | 0 / 0 |
| Extension full | 100,000 / 12 | 100,000 / 12 | 0 / 0 |

The extension's withdrawal preserves the separate protocol claim of
5,422,606 shannons and 45 tokens. Its five trade quotes cover exact input
and exact output in both directions and a zero adjustment. The paired
gate checks that both callback routes produce the same indexed balance
sheet. It rejected a substituted vault OutPoint even when both supplied
reports carried that substitution.

The pinned node comparisons below used the same compiler, binary, signers
and genesis within each assurance pair. Both pairs reconstructed 22
Developer ProtocolBundles from frozen source. The extension run also
reproduced the exact ELF identities and signed bytes from the pre-index
fixture.

| Paired lane | Commits per mode | Signed rejections per mode | Architect ELFs | Developer report SHA-256 | Architect report SHA-256 |
| --- | ---: | ---: | ---: | --- | --- |
| Governed protocol fees | 30 | 10 | 15 | `256328dd3954069fcaa72a50b8c5176ff0f75ca562bd6d0190e591fa2b30c41d` | `a148107c3cd6ce70db1172708b5e0261ccd6017561a61343981698291f62a75f` |
| Governed extension fees | 32 | 12 | 17 | `6a4145dc56f4d717772bf2a9103407b70322d568c8653dafd98b766840434346` | `160b13d97ff10dbf5dde6cafe2407dd988e973946c02459be02af8b7edb24c4a` |

This work uses the existing checked Index, ProtocolBundle and generated
Cell layouts. It needs no compiler, parser, grammar or package resolver change.

### Independently backed extension settlement

The extension authority, rate governor and protocol beneficiary have
separate full Lock identities. The detached extension treasury gives the
extension authority an independently funded source for rebates and a
separate destination for charges. It also permits funding and withdrawal
while the original pool, rate state and protocol vaults stay live. These
are application custody and authorization choices. The Pool Lock still
checks the original curve, gross input and payout against the trader's
limits. The ExtensionState Type checks actual vault balances and commits
the authority's adjustment and the trader's aggregate debit cap in the
signed successor. [Extension rules](../../../examples/finance/extension-fees/README.md)

The signed VM comparison uses identical economic inputs and scope in the
child callback and State Type rate routes. It funds the extension vaults,
executes both directions and both amount modes, includes a zero adjustment,
and withdraws the exact remaining extension balances. Both paths check
wallet proceeds, LP reserves and protocol accrual against the original
BigInt model. The separate adjustment is checked by the same Type in both
paths. This comparison isolates the rate execution choice. Comparing
results returned by a child with results checked by a receipt Type remains
part of the custom-accounting work.

The SDK now emits the bounded adjustment witness and exports the
deployment-specific Pool Lock, ExtensionState and vault Lock with their
frozen contexts. The fixed return record, typed Cell views, bounded
witness readers and packed hash compile through the existing compiler
and independent artifact checker. All 23 exported ELFs pass independent
production verification with source checks. Both child exports have the
same ELFs, lowering records, source maps, locks and frozen contexts.

| Signed swap | Child cycles | State Type cycles |
| --- | ---: | ---: |
| CKB-for-token exact input with charge | 5,351,103 | 5,249,750 |
| Token-for-CKB exact input with rebate | 5,367,620 | 5,213,487 |
| CKB-for-token exact output with rebate | 5,368,429 | 5,264,600 |
| Token-for-CKB exact output with charge | 5,339,727 | 5,264,651 |
| Token-for-CKB exact input with zero adjustment | 5,353,695 | 5,240,110 |

Every swap uses 582 witness bytes. The State Type transactions use 5,209
serialized bytes. The child transactions add one 37-byte callback CellDep.
Both paths settle with reserves of 50,684,764,812 shannons and 493,536 token
units. The protocol vaults retain 5,422,606 shannons and 45 token units. The
extension authority withdraws 100,000 shannons and 12 token units from the
extension vaults and recovers no occupied capacity. The same signed checks
reject a stale adjustment receipt, a missing extension, a wrong authority,
a lower aggregate cap, charges above the pinned maximum, an unbacked rebate
and a noncanonical zero, as well as an attempted extension withdrawal by the
protocol beneficiary.

The repeated export also reproduced a source-verification limitation.
Moving its directory caused disk verification to read the original absolute
paths, although the source content and checked code still matched. The
general `cellc verify-artifact --verify-sources --source-remap` option now
verifies an explicitly relocated source tree against the original identities
and per-file checks. This change is in CLI source verification. The
application required no changes to the compiler, grammar or package resolver.
[Verification procedure](../../wiki/Tutorial-06-Metadata-Verification-and-Production-Gates.md#verify-an-artifact)

### Extension settlement on the pinned node

The `fee-extension` lane runs both rate routes on CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` using the locked integration
genesis. It deploys the ordinary extension Type and vault Lock, funds a
separate signing wallet and submits each transaction through the same
ProtocolBundle and SDK signing path as the protocol treasury lane. A live
read after the funding and withdrawal transactions checks the original Pool,
FeeState and protocol vaults at their existing OutPoints.
[Reproduction command](../../../examples/ckb-sdk-builder/README.md#extension-charges-and-rebates-on-the-pinned-node)

The matched fixture uses the signed VM swap amounts with the same
extension, rate governor and beneficiary roles and exact trade limits in
both deployments. It also opens and redeems an LP holding while the
extension vault OutPoints remain live. The node dry runs use signed
candidates for a wrong approval Lock, a one-shannon vault deficit, a debit
one unit beyond the trader's cap, a replayed receipt, and a withdrawal by
the protocol beneficiary. The debit-cap mutation commits the changed
witness into the continuing ExtensionState before signing. Both routes
continue to use the shared ExtensionState verifier.

The first node run exposed a wallet bookkeeping error in the shared native
liquidity builder. LP redemption consumes the share Cell and creates two
separate payouts, while the asset Cells returned by deposit stay live. The
builder had replaced both wallet pointers with the payouts. It now returns
the confirmed payout OutPoints separately and checks their values against
the quote. The extension fixture reads the still-live deposit refunds and
the separate redemption payouts before summing the trader's balance.
[Native liquidity builder](../../../examples/ckb-sdk-builder/examples/finance_node/native_pool.rs)

Each route confirms 11 financial transactions and records six signed Script
rejections at the node, including the inherited beneficiary rate-update
check. The swap balances match case by case. Both routes mint and redeem
2,495,643 LP units. Round-trip rounding adds one shannon and one token unit
to the pool. The final reserves are 50,684,764,813 shannons and 493,537
token units. The protocol vaults retain 5,422,606 shannons and 45 token
units. Extension withdrawal pays 100,000 shannons and 12 token units.
The empty extension state and vaults retain 55,700,000,001 shannons of
capacity. The trader's live refund and payout Cells total 199,309,912,581
shannons of principal and 406,416 token units.

| Confirmed swap | Child preflight cycles | State Type preflight cycles |
| --- | ---: | ---: |
| CKB-for-token exact input with charge | 5,376,092 | 5,247,876 |
| Token-for-CKB exact input with rebate | 5,318,391 | 5,197,227 |
| CKB-for-token exact output with rebate | 5,374,582 | 5,248,907 |
| Token-for-CKB exact output with charge | 5,372,280 | 5,164,194 |
| Token-for-CKB exact input with zero adjustment | 5,387,301 | 5,187,016 |

Both routes use the same 6,000,000-cycle fixture ceiling. The node's
estimate agrees with the transaction pool cycles for each swap. Child and
State Type transactions use 5,283 and 5,246 serialized bytes respectively,
with 582 witness bytes in both routes. The difference is one callback CellDep.

The final `finance-node-report.json` records financial blocks 264–294 and
552–582. Its SHA-256 is
`eb2bc3c512417a7c278afb734878ec158e1496819ae3ce685ae4b52263d2c703`.
The existing protocol treasury lane also passes with the shared liquidity
builder and reproduces its final reserve and beneficiary balances. This
round required an SDK example fix. The compiler, grammar and package
resolver already support the admitted transaction shapes.

### Independent linear inventory pricing

One ordinary package implements an independent linear inventory curve. It
checks the prior snapshot against its cumulative price, selects the integer
trade size, prices any whole-unit fee, and returns the complete quote with
the exact output, upfront debit and separate rebate. The Rust client and
the linked CKB action compare both directions and both amount modes with
explicit per-unit summation. The on-chain boundary cases also check
unattainable reverse payouts, maximum inventory, the aggregate debit cap
and the allocation of whole fees.
[Pricing and test procedure](../../../examples/finance/inventory-curve/README.md)

Each compiler setting checks the same 12,096 summation vectors and 24
boundary cases. Eleven mismatched results per setting check the acceptance
flag and every numeric field. The independent checker admits both typed and
machine records before CKB-VM runs the vectors.

| Linked quote action | ELF bytes | Peak fixture cycles |
| --- | ---: | ---: |
| Standard | 21,912 | 250,300 |
| Optimizations disabled | 25,768 | 261,207 |

The first production build exposed a general lowering defect. The read of a
record field inside the reverse quote's loop was reused after an exit that
could bypass it. A standalone witness record and a loop with an early
`break` also returned `V2419`. Lowering now scopes cached fields to the
counted loop body and to the individual iterations of breakable fixed-array
loops. A subsequent field read therefore has a definition on every incoming
path. The same independent definition check accepts the production artifact.
The cache advances to v328. The grammar and package resolver already express
the necessary program and dependency closure.
[Loop regressions](../../../tests/control_flow.rs)

### Exact byte results from a trusted child

The inventory quote occupies 81 bytes with a Boolean and ten 64-bit
amounts. The actual debit and exact output both matter when exact-input
pricing refunds the unused part of the cap. The general-purpose
`bytes-output-v1:N` adapter carries 1–128 bytes through the same exact
CellDep data-hash binding as the existing scalar adapter. The read
continues across short successful chunks and publishes the result only
after exact stream closure and a successful child exit.
[Trusted child adapter](../../CELLSCRIPT_TRUSTED_EXTERNAL_VERIFIERS.md#evidence-and-checker-boundary)

CKB-VM tests transfer an 81-byte fixture in chunks of 8, 72 and 1 bytes.
They also cover widths of 1, 16 and 128 bytes, early EOF, an extra byte,
a changed CellDep and a nonzero child exit. Source comparisons reject wrong
payload bytes. The independent checker rejects rebound machine artifacts
that change the declared read width or the pointer published to the
caller. The fixture exercises the quote's transport width.
[Transport tests](../../../tests/trusted_external.rs)

The compiler now recognizes fixed child results as caller-owned byte values
for ordinary fixed-array comparison. The deployment manifest binds
the exact width with its existing trusted-verifier schema. This change
uses the current source grammar and lock resolver. Cache generation v329
refreshes the affected compile products.

### Signed inventory quote comparison

Both routes run the same linked quote function on the transaction's spent
inventory book and signed request. They enforce the same curve identity,
fees, amount limits, acceptance bit and successor book. The fixture signs
complete transactions, including fresh signatures on changed requests and
outputs, using the same owner Lock and generated entry and book codecs.
[Application fixture](../../../tests/support/finance_inventory_hooks.rs)

The child route pins the CellDep code hash and compares the hash of its
81 returned bytes against the signed expected quote hash. The receipt Type
checks the same quote and computes a transaction-specific operation hash.
The caller verifies exact receipt Type code, pool argument, operation hash
and quote hash. Each changed quote field rejects in both routes. The child
route rejects a substituted CellDep. The receipt route rejects an altered
operation hash even when the quote matches.
[Inventory hook package](../../../examples/finance/inventory-hook/README.md)

The compiler repair was a direct packed writer. The ABI and standalone
checker reuse the checked fixed-byte writer and derive the length from the
owned value's layout. The child writes the actual returned record without
a second per-field codec. The grammar and package resolver already express
the program and frozen dependency closure. Cache generation v330 refreshes
the affected artifacts.

The receipt uses a persistent Cell. The fixture creates it and executes a
separate signed reclamation under the holder's Lock. The child result exists
only during verification. These architectural costs are independent of the compiler's
prior one-word result limit. The following measurements cover signed quote
verification and book succession. The later live settlement includes
reserve custody and per-asset balance reconciliation.

| Signed operation | Child cycles | Receipt cycles |
| --- | ---: | ---: |
| Buy, exact input | 1,890,423 | 1,870,119 |
| Sell, exact input with rebate | 1,851,358 | 1,845,395 |
| Buy, exact output with charge | 1,857,483 | 1,834,463 |
| Sell, exact output | 1,887,057 | 1,872,683 |

The child transactions used 880 bytes, including 185 witness bytes. Receipt
transactions used 1,211 bytes, including 201 witness bytes, and reserved
239 CKB of occupied capacity for the receipt. These figures are from CKB-VM
execution of the matched fixtures.

### Alternate-curve swaps with asset custody

The settlement layer reconstructs the 81-byte quote from the actual
principal vaults, trader wallets, LP fees, protocol fees and extension
balances. The accepted curve result must equal that reconstructed quote
and the signed expectation. An input's full OutPoint binds each of the
vaults and the immutable configuration to its sibling position beside the
spent pool book. The pool Type and custody Lock authenticate the
continuing deployment. The two enforcing asset Type groups also check
conservation independently. The trader and extension authority sign the
same entry witness separately.
[Fixed transaction roles](../../../examples/finance/inventory-settlement/README.md)

The generalized settlement is shared by three deployments. The direct
baseline evaluates the curve in the pool Type, the child returns the
packed quote from its exact CellDep, and the receipt Type checks the
packed quote for the exact operation. The following line items apply to
all three routes. Positive numbers increase the corresponding balance.

| Signed swap | Sold-asset wallet | Sold-asset principal | LP fee | Protocol fee | Extension | Bought-asset principal | Bought-asset wallet |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Buy, exact input | −26 A | +25 A | +1 A | 0 | 0 | −2 B | +2 B |
| Sell, exact input with rebate | −3 B | +3 B | +1 B | 0 | −1 B | −30 A | +30 A |
| Buy, exact output with charge | −179 A | +165 A | +5 A | +1 A | +8 A | −10 B | +10 B |
| Sell, exact output | −4 B | +3 B | +1 B | 0 | 0 | −30 A | +30 A |

| Signed swap | Direct cycles | Child cycles | Receipt cycles |
| --- | ---: | ---: | ---: |
| Buy, exact input | 3,758,946 | 3,862,301 | 3,816,140 |
| Sell, exact input with rebate | 3,719,306 | 3,805,465 | 3,799,947 |
| Buy, exact output with charge | 3,731,602 | 3,826,856 | 3,818,287 |
| Sell, exact output | 3,746,872 | 3,836,221 | 3,827,546 |

The transactions take 4,528 bytes for direct execution, 4,565 bytes for
the child and 4,896 bytes for the receipt Type. The receipt occupies 239 CKB.
The signed rejection cases redirect a payout, substitute a same-balance
vault, overdraw a rebate, redirect a protocol fee, omit a charge, omit the
authority's matching intent or exceed the signed debit cap. Each deployment
also commits a buy in the local fixture and spends its authenticated
successor on a reverse trade. The principal returns to 65 A and 90 B. The
LP balances finish at 5 A and 1 B, protocol balances at 1 A and 0 B, and
extension balances at 10 A and 2 B.
[Reproducible settlement and archives](../../../examples/finance/inventory-settlement/README.md)

Fresh CKB-VM contexts replayed all 60 archived cases from the three
deployments, including 30 accepted and 30 rejected cases.
[Independent replay procedure](../../CELLSCRIPT_FINANCE_ARCHIVE_REPLAY.md)

Combining the quote transport with a larger controller exposed a verifier
addressing defect. The transport verified the CellDep hash and adapter at
physical ELF addresses. The nested memory pass collapses relaxed branch
pairs and then uses logical instruction addresses. The pass now projects
both the checked call address and the bound on its publication sequence
through the branch address map. The physical hash proof and the logical
caller frame proof retain their respective checks. The existing grammar
and package resolver cover the settlement package.

### Pinned-node inventory settlement

The node lane generates each deployment from the controller template used
by the signed VM fixture. It funds production-checked code, two enforcing
asset Types and a separate pool for each route. The existing ProtocolBundle
path materializes each swap, resolves the live inputs and code dependencies,
and signs the trader and extension authority with the upstream Rust SDK.
Each trade consumes the prior confirmed book and vaults. The fixture
compares the next book and all ten asset balances with the off-chain quote
and a fixed line-item ledger. It uses the repository's CKB 0.207.0 pin
`f7fa4436737756f97a24e254f22c13a36316ecea` and Rust SDK `v5.1.0`.
[Pinned-node reproduction](../../../examples/ckb-sdk-builder/README.md#alternate-curve-inventory-settlement)

All 12 swaps committed. The three routes produced the same ten balances
after each operation. They finished with principal of 170 A and 83 B,
wallet balances of 999,814 A and 999,914 B, LP fees of 5 A and 2 B,
protocol fees of 1 A and 0 B, and extension balances of 10 A and 1 B.
Twenty signed dry runs rejected principal diversion, a missing authority
witness, or a debit above the signed cap. The child route also rejected a
substituted CellDep and the receipt route rejected a changed operation
commitment. Each rejection matched the expected verifier and exit code.

| Signed swap | Direct cycles | Child cycles | Receipt cycles |
| --- | ---: | ---: | ---: |
| Buy, exact input | 3,745,526 | 3,891,867 | 3,785,114 |
| Sell, exact input with rebate | 3,701,073 | 3,824,420 | 3,787,389 |
| Buy, exact output with charge | 3,730,375 | 3,864,625 | 3,792,657 |
| Sell, exact output | 3,715,220 | 3,885,087 | 3,809,492 |

The node's cycle estimates and transaction-pool measurements agreed. The
direct route used 4,528 transaction bytes and 614 witness bytes. The child
used 4,565 and 614. The receipt used 4,896 and 630 and occupied an additional
239 CKB. The receipt used 37,031 to 106,753 fewer cycles than the child.
The child returns the quote within the transaction, with no receipt Cell to
fund or reclaim. The direct baseline used the fewest cycles and bytes in
each of these four operations. These measurements cover the fixed inventory
profile and its signed state transitions.

The node fixture needed additional plain CKB funding for the fixed genesis
outputs and the fee. The missing-authority case now checks the precise
`WitnessFieldAbsent` result. The shared deployment generator uses the
existing grammar, package resolver and exact callback ABI. The seven
exported ELFs passed independent production artifact and source verification.
The SHA-256 of `finance-node-report.json` was
`9e2a16a05d92f5144ed678c0a481aa0edd7dee9e743050178f607a7ddbd4a9ca`.

### Owner-funded inventory lifecycle

This deployment adds an immutable inventory owner to the existing custody
and extension authority. The owner can change the unsold tail of the
pricing schedule with the extension authority's signature. The sold count,
the cumulative A backing, and all prices for the retained schedule are
preserved. The extension authority can collect a funded amount from its
extension vault into its own wallet. A donor supplies real B units for a
credit to that vault. LP and protocol fees retain their separate balances.
[Operation modes and signed limits](../../../examples/finance/inventory-settlement/README.md#owner-funded-liquidity-and-extension-collection)

Stock movements are explicit on the ledger. The purchase first earns 5 A
of LP fees, 1 A of protocol fees and an 8 A extension charge. Adding 20 B
costs the owner 23 B with a 3 B extension charge. Removing 10 B pays 13 B
with a 3 B funded rebate. A separate 7 B donation funds the extension.
The authority collects 6 B and 8 A. The final signed reversal spends the
resized book and leaves principal of 65 A and 100 B, LP fees of 5 A and 1 B,
protocol fees of 1 A and 0 B, and extension balances of 2 A and 3 B.

All three deployments use the same stock, account, fee, authority and
predecessor checks. The controller reconstructs the 81-byte adjustment
from packed Cells and the accounting equation, then compares it with the
direct result, the exact child result or the operation-bound receipt Type.
The existing package grammar expresses the new modes. The deployment
generator binds two separately named operations to exact callback identities
where enabled, with the original swap entry still available.

The pinned private node committed all 21 lifecycle transactions, including
the two swaps per route, and matched all ten live balances at every step.
Six signed dry runs matched the controller and its assertion error when
the candidate omitted the charge or directed an extension payout to the
trader. The VM suite also rejects a debit above the owner cap, a payout
below the floor, an authority-only stock change and an overdrawn vault.

| Pinned-node adjustment | Direct cycles | Child cycles | Receipt cycles |
| --- | ---: | ---: | ---: |
| Add stock with a charge | 3,734,943 | 3,822,286 | 3,778,015 |
| Remove stock with a rebate | 3,715,321 | 3,805,149 | 3,806,824 |
| Donate B | 3,701,906 | 3,817,915 | 3,769,485 |
| Collect extension B | 2,076,374 | 2,158,538 | 2,125,074 |
| Collect extension A | 2,046,182 | 2,150,360 | 2,140,461 |

The node estimate and pool cycle counts agreed. For operations with both
signer groups, the direct, child and receipt transactions took 4,528,
4,602 and 4,933 bytes respectively. The withdrawals use one signer group
and took 4,459, 4,533 and 4,864 bytes. The receipt occupies an extra 239
CKB. It used fewer cycles than the child for four adjustments and used
1,675 more cycles for the rebated stock removal. The child carries its
result within execution and avoids a persistent receipt Cell. Both
routes add code dependencies for the independent swap and adjustment
entries. The direct baseline took the fewest cycles and bytes throughout.

All nine exported ELFs passed independent production artifact and source
verification. The pinned-node report SHA-256 was
`ff764952afa95024885dd6d1e66d1201142330b626219278cdb4c5900b959016`.
[Pinned-node command](../../../examples/ckb-sdk-builder/README.md#alternate-curve-inventory-settlement)

The three separate VM archives replayed 33 accepted and 18 rejected
transactions in fresh contexts. The swap-only node lane also repeated all
12 committed transactions and 20 signed rejections with the shared
controller generator. Its report SHA-256 was
`7ef8c1275b6f2e68f91953a90c35593eab9ebf291dcc370cbdfca084c4ffa7f5`.
[Archive replay procedure](../../CELLSCRIPT_FINANCE_ARCHIVE_REPLAY.md)

### Extension-aware inventory quotes

The SDK reads `InventoryBook` and `InventoryConfig` using the controller's
generated fixed-cell codecs. It checks the live principal, fee and
extension vaults, the corresponding authority and trader Cells, and the
exact controller, asset, custody and callback executables. The input
and dependency observations use the same confirmed tip. The SDK refreshes
them after preparing the ProtocolBundle and before signing.

The calculator uses the observed stock, curve parameters, reserves, fee
rate and protocol share. A charge or rebate must fit the configuration's
permission bits and cap, and the selected authority signs the transaction.
A rebate must fit the live sold-asset extension vault. The user's limit
applies to the upfront debit. The rebate affects
ranking after that limit is checked. Exact input can leave budget unspent.
Exact output must be reachable at a discrete unit boundary.

The current controller ABI assigns all fourteen inputs to fixed roles.
These quotes compete as standalone legs. The split search reports that
standalone settlement is required. Unknown extension contracts can be
identified as unsupported. The node fixture compares the same bounds,
fees and actual asset ledger for direct calculation, a hash-bound child
result and a Type receipt, using the ordinary generated witness ABI.

The previous Developer archive failed direct-mode frozen replay because
compiling the child later inserted an environment table into the hook
manifest already bound by the direct package's lockfile. The fixture now
pins each executable package's environment before writing the first
lock. The resolver continues to check the exact dependency manifest
digest. The fix is in SDK deployment setup.
[Inventory acceptance commands](../../../examples/ckb-sdk-builder/README.md#alternate-curve-inventory-settlement)

The paired Developer and Architect runs matched 24 confirmed
transactions and 20 signed verifier rejections. Each run checked 61
authored Script group occurrences. Developer replay reproduced all 12
settlement reports from frozen source with zero independent sidecars.
All seven Architect ELFs passed standalone production verification with
source verification.

The three deliveries agreed on all four prices and the complete
participant ledger. In the rebated sale, the trader funds four units of
gross debit and receives one back. The gross limit still applies to four
units. The earlier inventory fixture's signed bytes and deployed ELFs
match the new run. The owner-funded inventory regression also matched
its earlier signed transactions and replayed the direct buy from frozen
source.

| Run | Node report SHA-256 |
| --- | --- |
| Developer | `11525171109f750b251466cb84613fd734966303b6e54c58175501311b1ca7d4` |
| Architect | `a564d5daf936a0d7e4be2d5b94d8f9afc6649258e72fb132e5ab1708b2f108cb` |
| Owner-funded Developer regression | `cddd2b365830d10e00edeedd5dd6a90e2f8a0f86fe5b9b24d1f80a05bd5e5add` |

#### Live return-delta and shared-LP quotes

The route SDK reads the controller's admitted witness and fixed
configuration layouts. A before-swap adjustment uses the sold-asset
extension vault. An after-swap adjustment uses the bought-asset vault.
Each phase requires its own grant and checks its cap, backing and
successor balance. Exact-output search targets the final wallet receipt
and ranks eligible routes by net debit after checking the gross input limit.
The shared-LP path also reads its exact share configuration.

The signed fixture resolves the admitted code Cells and all fourteen
inputs at the selected tip, then repeats the freshness check before
signing. The pairing tool checks the live quote coordinates and effects
against the signed inputs and its independently recomputed result.
Direct calculation, exact child execution and Type receipt delivery
each follow the same authority, custody and settlement rules. The
delivery comparison therefore measures the cost of transporting and
checking a result, while the SDK change fixes the use of setup state
in place of live quote inputs.

The staged swap path uses existing compiler, grammar, ABI and package
contracts. Inventory remains a standalone leg because its deployed
controller assigns all transaction inputs to fixed roles.

At CKB 0.207.0 with CKB SDK Rust v5.1.0, each assurance mode
committed 15 swaps from live return-delta quotes and six from live
shared-LP quotes. The three deliveries agreed on the wallet postings.
In both profiles, the exact-output buy debits 157 units and credits 10
after the bought-asset rebate. The table compares the same economic
order under each result delivery.

| Result delivery | Return-delta buy cycles | Shared-LP buy cycles | Return-delta signed bytes | Shared-LP signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Direct | 3,708,913 | 3,739,331 | 4,576 | 4,706 |
| Exact child | 3,885,793 | 3,836,377 | 4,650 | 4,780 |
| Receipt Type | 3,831,637 | 3,822,372 | 4,981 | 5,111 |

| Profile | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Return deltas | `490788ec200b4876ffb37b21229fdffdb281cc4f0d09a0a1359b7e5fa92ccfec` | `216a42bc5554291483cd53d341ee2a7f549f9b8ea66d93f4c50f7b230b3e0264` |
| Shared LP | `7a6e1b09f91938058a4b503348d8c4c23dc54aa605d62f14c5fd9cea723971ff` | `bbb7f19e9216c47c7cf00e627bb5de52fec580e651eeb9c5b6b4f3d808f161c5` |

The original inventory profile passed its 24 commitments and 20
verifier rejections in a separate Developer regression run. The paired
checks reproduced 27 return-delta and 18 shared-LP Developer bundles
from frozen sources. Standalone production verification accepted
nine return-delta and eleven shared-LP Architect ELFs. Replacing
the bought-asset vault coordinate with the sold-asset vault in both
copies of a return-delta report failed the paired evidence check at
the signed input comparison.
[SDK contract](../../../examples/finance_client/README.md) · [Paired node commands](../../../examples/ckb-sdk-builder/README.md#inventory-return-delta-permissions)

### Scoped signed swap intents

The mandate's CKB Type ID binds one live nonce to the exact pool, owner,
delegate, recipient, assets, debit and credit limits, fee limit and
custody-capacity limit. Both authorization paths enforce those terms in the
same Lock. The pool performs the existing composed A-for-B reserve checks.
The registered path refers to a commitment written by an owner-signed
transaction. The detached path carries an owner BIP340 signature over the
same message. The delegate signs the final transaction with the native
CKB Lock in both paths. A new pool predecessor can change the quote and
raw transaction while preserving the owner's nonce and message. The old
delegate signature rejects on the rebuilt transaction. Execution and
revocation spend the same mandate predecessor. The owner can close the
mandate with the remaining A and capacity less the fee.
[Package and signed byte layout](../../../examples/finance/signed-intent/README.md)

| Authorization path | Swap cycles | Swap bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Registered | 4,111,036 | 3,331 | 413 |
| Detached | 7,753,168 | 3,331 | 413 |

The comparison uses the same raw transaction, pool predecessor, custody
Cells and recipient. Both witnesses use the fixed 64-byte signature field.
The registered path used a separate 1,349-byte registration transaction at
2,722,147 cycles. The detached path also executed in VM preflight with an
empty registration field. It shifts owner authorization off chain and pays
the signature verification cost when the delegate executes the swap. The
fixture also checks that an authentic second pool with identical assets
cannot satisfy the signed pool scope.

The independent archive replay reproduced 19 accepted and 20 rejected
cases from archive `80d9f849c47acc358fba2917eb8be7418a246d1971296ee7fb2e75baffef7ede`.
The archive producer now captures direct code Cells referenced by individual
candidates, including the substituted verifier in the negative case. Replay
uses each transaction's original serialized dependency order.
[Archive replay procedure](../../CELLSCRIPT_FINANCE_ARCHIVE_REPLAY.md)

The signing path exposed a general checker limitation when a typed Cell
read and a pinned BIP340 witness share a caller. PIPE and SPAWN already had
exact machine checks for private buffers and status guards. The lifetime
checker now uses those validated contracts. The WAIT summary validates
its entire private frame, exit-byte read and status forwarding. The
mutation test rejects changes that move the exit-byte pointer to the
saved-return slot or the caller frame.
[BIP340 verifier ABI](../../CELLSCRIPT_SIGNATURE_VERIFIER_ABI.md)

The initial measurements above used the genesis frozen in the signed
message. The compiler now admits `HeaderDepView.hash` as an ordinary typed
projection. It reads the exact 208-byte packed Header and computes CKB
BLAKE2b-256 over all of it. The checker binds the HeaderDep source, index
domain, syscall status, exact width, complete digest path and caller-owned
32-byte output. The source grammar and package format already express this
property and its use.

Registration and both execution modes compare HeaderDep 0 with the frozen
genesis. The two execution modes reject an absent header and a different
resolved header even when their authorizations are otherwise valid.
Revocation and refund retain their native owner checks. Both paths use the
same raw transaction, pool predecessor, custody Cells, signer and recipient.

| Authorization path with genesis check | Swap cycles | Swap bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Registered | 4,126,443 | 3,363 | 413 |
| Detached | 7,768,575 | 3,363 | 413 |

The header raises both swap costs by 15,407 cycles and 32 transaction bytes.
The first registered authorization used 2,735,472 cycles and 1,381 bytes in
a separate owner-signed transaction. The VM archive includes packed Header
resolutions so replay can reconstruct fresh contexts. These fixtures use
synthetic resolved headers. CKB consensus checks HeaderDep membership in
the current canonical chain. The scoped typed-asset Claim mandate uses the same genesis and nonce boundaries with its own operation domain.
[Pinned CKB HeaderDep validation](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/verification/contextual/src/contextual_block_verifier.rs#L74-L84)

[Hook execution contract](https://github.com/CellScript-Labs/CellScript/issues/69)
[Fee policy](https://github.com/CellScript-Labs/CellScript/issues/70) · [Custom accounting](https://github.com/CellScript-Labs/CellScript/issues/71) · [Signed intents](https://github.com/CellScript-Labs/CellScript/issues/76)

#### Signed intent acceptance on the pinned CKB node

The `signed-intent` lane runs against CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` with ckb-sdk-rust v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Registration and execution
take the private chain's actual genesis hash from block 0. The node
resolves the pinned BIP340 child as a direct CellDep at index 8. The same
compiled Lock checks both paths and the public SDK resolves and signs
each candidate. [Reproduction command](../../../examples/ckb-sdk-builder/README.md#signed-swap-intents)

| Authorization path | Node cycles | Serialized transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Registered | 4,135,272 | 3,400 | 413 |
| Detached | 7,777,404 | 3,400 | 413 |

The two candidates share the complete raw transaction, including all inputs,
outputs, HeaderDeps, CellDeps and the 1 CKB fixture fee. Only the mandate
Lock witness differs. Dry-run and transaction-pool cycle counts match for
each candidate. The registered path uses 3,642,132 fewer cycles during
settlement and requires an earlier owner-signed transaction. The first
registration used 2,734,293 cycles and 1,418 bytes. The detached path
preflight succeeds before registration and uses one settlement transaction.
These are costs of the two authorization designs under matched settlement
requirements.

The node committed thirteen transactions. The lifecycle commits a
detached swap after a market trade consumes the original pool predecessor.
The replacement keeps the original owner signature and uses a new
delegate signature. The original signed transaction is rejected when
submitted with its stale input. The node also commits an independently
registered swap, an owner revocation and a refund of exactly 2,000
unspent asset A units. Eight signed dry runs reach the mandate Lock and
reject. They cover missing registration, a missing or wrong resolved
header, nonce reuse and revocation. The non-genesis negative is an
actual canonical header on the same node.

For this run the application forwarded explicit HeaderDeps through the
transaction materializer and used independent ProtocolBundle admission
for a single authored group. ProtocolBundle evidence files use the
witness-inclusive candidate hash so two authorizations of the same raw
transaction retain separate reports. These are builder and evidence
changes. The existing source grammar, compiler and package resolver
support the complete swap fixture without changes.

The signed-intent ELF data hash is
`45d8ceae5c6c1a4a8be24aa8b0f19a64183875d0e0c92f059e02a478445ae34d`.
All eight CellScript ELF exports pass
`cellc verify-artifact --production --verify-sources`. The captured
`finance-node-report.json` has SHA-256
`d43e75296f789366e87bc776a680cee562ba2968fa699854d6a99bdfae9b24a9`.
Measurements describe a disposable private node and this fixture.
Independent review and frozen financial resource ceilings remain open.

### Signed command boundaries and competing nonces

The earlier signed two-order cases remain the evidence for ordered credit
between swaps. The four-wallet signed batch now admits a single operation
in the node pool and still commits all eight operations at the upper
bound. A zero-operation receipt and a nine-operation receipt both reach
the receipt Type and fail. The nine-operation candidate splits the existing
12-unit payment into two six-unit payments. It keeps the same input Cells,
economic outputs and curve proof. The SDK also rejects both out-of-range
counts. The paired checker independently reconstructs the accepted
single-operation balance and binds both rejected counts to their signed
reference transactions.

The selected migration swap is optional when the holder prepares the plan.
After selection, its signed limit applies to the settlement. In both
receipt designs, the fixture signs a floor one unit above the original
swap's payout and retains the original economic outputs and proof. The
SDK reports a failed rebalance for that order. The destination receipt
rejects the signed candidate, and the original transaction can still be
rebuilt and settled under its original terms. The existing explicit skip
and full-exit cases retain their separate plans.

For signed intents, two settlement candidates and an owner revocation
pass preflight on the same live mandate Cell. The two settlements use
different delegate fee inputs with the same owner authorization. When
one settlement confirms, the node rejects the exact previously signed
execution and revocation competitors as stale. At a later nonce, the
owner revocation confirms first and the node rejects the already admitted
settlement as stale. The advanced nonce also rejects the old signature
when rebuilt with live inputs. Two confirmed swaps each debit 2,000 units
from custody. The refund returns the remaining 2,000 units to the owner.

The pinned-node runs exercise both confirmation orders using the existing
authorization and receipt rules. The rejected transactions are the
original signed candidates submitted after the winner confirms. The
existing compiler, source grammar, witness ABI, and locked package
resolution support all these cases.

| Batch candidate | Node outcome | Cycles | Signed bytes | Witness bytes |
| --- | --- | ---: | ---: | ---: |
| One operation | Preflight accepted | 7,808,716 | 5,864 | 1,858 |
| Eight operations | Committed | 9,005,174 | 8,971 | 4,662 |

Both candidates fit the existing 16,000,000-cycle, 14,336-byte, and
10,240-witness-byte ceilings. The node rejects both out-of-range counts
and the failed selected rebalance at the receipt Type with exit code 5.
All eight node runs used CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` and the same application and
compiler binaries. The four Developer and Architect pairs completed
12 frozen-source bundle replays and independently verified 34 authored
ELF instances. The intent checker authenticated the external BIP340 ELF
through its exact pinned deployment bytes. The archived checkers also
rejected a substituted nonce winner, a missing empty-command rejection,
and a failed rebalance reported as a commitment.

| Lane | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Ordered batch | `bfcca10521e6b96b8889e3f9a2684464271dc4e121e5fc172b038630f9fb3a5c` | `5e48b96a896a17a2805001447263f01b910294845ba01387a151baa2b110f32e` |
| Migration, split receipt | `118f7609b0ffb5422f5d66cd8dcded364d1c916989b9356894459b1605c605f6` | `3b248e4d6aea7b2387e6ea7c20db9b0c9b2608aff375661a7c7eafc4543b9af7` |
| Migration, unified receipt | `9f5b192fc9417cd53c392f2a4fb3db6ef4e7a6730cb2328164302d5f444d1195` | `4887dd67f5ff6fc88bc7d98e44228aa62636c68b142075761e0982d5de28e2fb` |
| Signed intent | `ba93c8f275ddfc8ce0e993e61c4d60143870df410084ceac2c53902c634e60b8` | `60887ce5bb5e64916a9a397d599e2d1da40c6068e02ad57830c253d821ff81f8` |

[Ordered batch reproduction](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture) ·
[Position migration reproduction](../../../examples/ckb-sdk-builder/README.md#atomic-concentrated-position-migration) ·
[Signed intent reproduction](../../../examples/ckb-sdk-builder/README.md#signed-swap-intents)

### Scoped signed claim redemption

The [delegated Claim Lock](../../../examples/finance/signed-claim-intent/README.md)
binds a Type ID mandate, exact vault and controller, claim Type, underlying
asset Type, delegate, recipient, amount interval, fee ceiling and payment
capacity ceiling. The existing claim Type and reserve Lock still enforce
one-to-one backing, exact payment and custody capacity. Only the mandate
Lock grants delegated spending authority. The state input precedes the
ticket to give the mandate Lock and claim Type separate witness slots.
The compiler reads each CellDataView in its owning invocation. The bounded
profile uses the existing grammar, ABI and package closure.

The matched VM candidates both burn 2,500 claim units from the same vault
and nonce and pay the same recipient. They have identical raw transaction
bytes and native delegate signatures.

| Claim authorization | CKB-VM cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Registered | 2,991,190 | 2,672 | 305 |
| Detached | 6,633,322 | 2,672 | 305 |

The first owner registration uses 2,726,095 cycles and 1,344 bytes in a
separate signed transaction. Detached authorization uses no registration
transaction and costs 3,642,132 additional cycles in the matched redemption.
This is the same credential trade-off as the swap comparison, here exercised
with genuine claim accounting and the ordinary vault and reserve Scripts.

The owner-signed competing redemption consumes the original vault and reserve.
The delegate rebuilds the candidate using the same owner signature and a
fresh native signature. The fixture exercises both authorization modes,
wrong genesis and recipient, both amount limits, a foreign mandate instance,
nonce reuse and owner revocation. The last redemption burns the full
custodied balance and the owner recovers the exact capacity rebate. The
independently funded holder still has 3,500 units backed by 3,500 reserve
units. The partial ticket recovery also passes as a VM preflight.

The recorded archive contains 16 accepted and 12 rejected VM cases and is
identified by `3b1575d7289e3278b7094431d15114ea3e868b76dbd41e11f67a6d86e1950e58`.
The report SHA-256 is
`4b4631900a9e9e3dc7cb2801957429a88d056a8bed011894bf303c6886cf9f2c`.
The [fixture](../../../tests/support/finance_signed_claim.rs) builds the
replacement through the public ProtocolBundle and runs all groups.

The [SDK node lane](../../../examples/ckb-sdk-builder/README.md#delegated-typed-asset-claim-redemption)
uses CKB 0.207.0 at `f7fa4436737756f97a24e254f22c13a36316ecea` and SDK
v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Both candidates
spend the same live mandate, vault, reserve and Claim, with the actual
genesis HeaderDep and exact BIP340 code at direct CellDep index 7. Their raw
transaction hashes match. Their signed serialization differs only in the
mandate witness. For both candidates the node dry run and transaction pool
report the same cycles.

| Claim authorization | Private-node cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Registered | 3,014,353 | 2,709 | 305 |
| Detached | 6,656,485 | 2,709 | 305 |

The first registration commits at 2,729,222 cycles and 1,381 bytes. A
competing holder redemption commits before the original detached candidate
is submitted. The node rejects that original against the spent vault and
reserve. It commits the rebuilt candidate with an unchanged owner mandate
witness and a fresh delegate signature, then commits a separate registered
redemption. An old nonce and an explicitly revoked signature each fail
against live inputs. After the newly authorized full redemption, the owner
recovers exactly 100,000,000,000 shannons of ticket capacity. The live reserve
and independent claim both contain 3,500 asset units.

The node report records 13 committed transactions, 15 script rejections and
one stale-input rejection. All five deployed CellScript ELFs passed
standalone production-mode verification with exact source files. The node
report SHA-256 is
`bebcc643eae41372125cee2d288dbab4ffafcc444c9aa16c66a959a6bfe3a463`.
The SDK fixture uses the existing compiler, grammar and frozen package
resolution.

### Native CKB Claim authorization

The native entry binds the same immutable scope and nonce to a separate
signing domain under the zero-asset vault. The vault's available capacity
supplies the principal. The delegate signs a separate payment storage input
whose capacity exactly covers the occupied capacity of the recipient Cell.
Both authorization routes use the same vault and Claim Types, signer Lock,
transaction layout and genesis. The pinned CKB 0.207.0 node estimated and
accepted both variants of the same raw transaction. Only the mandate
witness differed. Each variant used 2,266 transaction bytes and 289 witness
bytes. The registered check used 2,921,955 cycles. The detached check used
6,564,087 cycles, a difference of 3,642,132 cycles for this transaction.

The native lane committed 19 transactions, observed 15 verifier rejections
and observed one stale-input rejection. The committed replacement used
the original owner authorization with a new delegate signature against the
live vault successor. After three delegated withdrawals, the recipient had
received 80 CKB above occupied capacity. The owner redeemed the other
40 CKB and recovered all 154 CKB of custody Cell capacity. The final vault
had zero capacity available for redemption. All five deployed CellScript
ELFs passed standalone production verification with exact source files.

The typed-asset regression on the same toolchain committed 13 transactions
and independently replayed 28 archived CKB-VM cases. Both entries build
with existing compiler, grammar and frozen package semantics. Separate
entries bind the different payment layouts and signed domains while sharing
the existing Claim Type and custody rules.

The native node report SHA-256 is
`1782e166d2835f8ab86b473031d6fb887e63bf86ee3bafffb0feb4927e0f88b8`.
The typed-asset node regression report SHA-256 is
`a2dc104f2a53b8b5cbb95d6e3cadcff119e7e00e0281a8d7e83a987aa73408d4`.
[Native node lane](../../../examples/ckb-sdk-builder/README.md#delegated-native-ckb-claim-redemption)

### Delegated Position fee collection

The Position owner transfers custody under an exact Type ID mandate. Both
authorization routes then apply the same fee bounds, delegate Lock,
position, pool, asset identities, capacity ceilings and nonce to a live
collection. The Position Type and pool verify the tick openings and
accounting through their existing entry points. They retain the current
owner payout requirement. The mandate therefore receives both fee Cells
and releases their exact capacity and asset amounts to the scoped
beneficiary in an owner-signed transaction. The pending state refers to the
exact sibling payment out points and lets the owner recover the Position
only after completing payment.

The pinned CKB 0.207.0 node accepted registered and detached signatures on
the same raw transaction for a 60-unit and 30-unit fee collection. Each
variant used 5,084 transaction bytes and 1,367 witness bytes. The registered
variant used 3,621,621 cycles and the detached variant used 7,263,753 cycles.
Only the mandate witness differed.

An independent donation consumed the pool predecessor. The delegate
rebuilt the transaction using the same owner signature, signed the new
transaction and collected 63 and 33 units. The second committed collection
used registration and paid 11 units on one side. The beneficiary received
both releases. Of the 82 and 36 fee units deposited throughout the fixture,
8 and 3 remained in the pool after the verified releases. The owner
recovered the 7,000-liquidity Position and all 100,000,000,000 shannons of
mandate capacity after revocation. The fixture records 18 committed
transactions, nine verifier rejections and one stale-input rejection.
The six deployed CellScript ELFs passed independent production-mode
verification against their exact frozen sources.

The corpus identified a compiler restriction at the BIP340 call. Its
hash preflight could use a named dependency index, while the verifier call
required a numeric literal. Both now accept the same resolved `u64`
constant and lower the verifier call to the same checked machine operand.
The range, dependency data hash and signature admission checks retain
their existing contracts. This required no parser syntax or package
resolver change. The separate fee release follows the existing Position
payout rule. The old compiler's literal-index build and the new compiler's
named-index build produced identical 57,624-byte deployed ELFs.

The node report SHA-256 is
`f4e54b650ccce601865a9d1e4aee137b57053dba89edac0eb09303c203af57b5`.
[Position transaction layout](../../../examples/finance/signed-position-intent/README.md)

### Atomic two-mandate swap batch

One delegate can settle two independently authorized A-for-B swaps against
distinct pool Type IDs. Both pool transitions use the existing composed
swap verifier. The mandate Lock uses the same checks for each leg's pool,
assets, bounds, signature authority and capacity as in a single trade.
Each mandate independently checks the common delegate and full fee.
The signed batch domain grants pairing permission at one live nonce.
Spending either mandate on revocation invalidates its local authorization
and prevents the entire batch from executing.

The pinned CKB 0.207.0 node accepted three variants of the same raw
transaction, all at 6,084 transaction bytes and 741 witness bytes. Each
detached proof added 3,642,141 cycles on this specimen.

| Owner proof pair | Cycles |
| --- | ---: |
| Registered and registered | 6,805,162 |
| Registered and detached | 10,447,303 |
| Detached and detached | 14,089,444 |

The initial quote paid 9,649 and 8,748 units. A competing trade spent the
second pool's predecessor. The rebuilt mixed batch paid 9,649 and 8,626
units with the unchanged permit witnesses and a fresh delegate signature.
The owners' nonces moved from `[1, 0]` to `[2, 1]`. The second holder
revoked their live permit and the verifier rejected the whole batch.
Replacing only that permit produced a successful batch and the nonces
became `[3, 3]`. The two mandate closures recovered 2,000 and 2,400
units of the funded asset. Both underlying asset supplies remained
1,000,000 units.

The batch run committed 20 transactions and recorded ten verifier
rejections and one stale-input rejection. Its six deployed CellScript
ELFs passed standalone production verification against exact frozen
sources. The single-swap regression committed 13 node transactions and
replayed 44 archived CKB-VM cases independently. The SDK records the
authorization preimages and exact transaction digests. The batch run used
the existing generated witness encoder and independent ProtocolBundle
admission for each Script group. It requires no compiler, grammar, or
package resolver change.

The batch node report SHA-256 is
`683af29b6ed8eced4dc71287cb9893f64e9185161bb98744dc4ef0cd41e58da3`.
The single-swap node regression report SHA-256 is
`179ced2bec830998ac3725e8456c87fe1da5ffbe913e248baececf2d51ba789d`.
[Batch scope and coordinates](../../../examples/finance/signed-intent/README.md#two-mandate-batch)

## Foundation branch integration

The roadmap reviewed `codex/defi-foundations` at `7031504db` and integrated
the compatible changes from `73fda22ba` and `47a81fb95` in `e34eea925`.
Independent admission shares fixed-result frame layouts and can represent
the same checked graph with numbered edges. It accepts the previous wire
form and binds the exact submitted encoding. The archived unified loop
specimen dropped from 4,918,820 to 4,003,748 bytes with the same ELF and
checker limits. On the split swap artifact, both wire forms passed the same
checker with the same ELF. Record size fell from 3,608,663 to 3,425,933 bytes.
The separate check took 24.224 seconds on the original and 24.621 seconds on
the compact record. These debug measurements establish an admission and size
improvement. The current source has its own
[matched signed comparison](#matched-range-receipt-architectures).
[Assurance measurements](ARTIFACT_ASSURANCE_ARCHITECTURE.md#architecture-candidates-on-the-recovered-records)

A ProtocolBundle with one authored direct Lock or Type group now uses the
same independent admission, live-resolution expectations and exact packing
as a bundle with several authored groups. Wallet Locks and other external
groups remain explicit in the underlying transaction. A standalone spawned
verifier cannot supply the direct group. This removes the two-authored-group
tooling restriction recorded in the native settlement and Position lifecycle
observations. The initial adapter regression exercised a direct Lock and a direct Type
with byte-identical transactions under independent admission.

The foundation branch's compiled-source experiment reported byte-identical
ELFs and matching raw and signed hashes across 44 committed split-control
transactions. That comparison measured execution parity on those transactions
under different artifact assurance policies. The paired Developer and
Architect modes below record the current application behavior. [Foundation branch measurements](https://github.com/CellScript-Labs/CellScript/blob/7031504dbdbb5cbce462f814d74f3488cdddb48a/docs/reports/0.36/ARTIFACT_ASSURANCE_ARCHITECTURE.md#architecture-candidates-on-the-recovered-records)

### Constant-product multi-pool route materialization

The route SDK gives single and split quotes a shared settlement view. A
materializer checks the quoted endpoints, continuous assets and amounts,
unique pool and predecessor identities, and the user's exact, minimum or
maximum amounts. It resolves the quoted pool and reserve Cells at the
same node tip, recomputes every leg and uses generated composed-swap
witnesses. The SDK accounts for the wallet's exact asset Types, Lock and
capacity funding. All legs and the wallet's net debit and credit settle
in one CKB transaction. No intermediate wallet Cell is needed for these
constant-product legs.

The four-pool fixture uses two pools from the input asset to an intermediate
asset and two from that intermediate asset to the output. One of the latter
pools reverses the asset order. For each amount mode, it builds and signs
the best single path and the best pool-disjoint split under the same
observed market, trader, bounds and node admission rules. The single path
passes signed dry-run and transaction-pool preflight. The split also commits.
A separate single-path exact-output transaction commits from the successors.
[Pinned-node fixture](../../../examples/ckb-sdk-builder/README.md#atomic-split-routes)

| Amount mode and path | Input spent | Output received | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Exact input, single path | 2,500 | 5,618 | 4,413,187 | 4,168 | 521 |
| Exact input, split | 2,500 | 5,759 | 7,531,530 | 7,084 | 913 |
| Exact output, single path | 3,759 | 5,000 | 4,455,116 | 4,168 | 521 |
| Exact output, split | 3,363 | 5,000 | 7,529,955 | 7,084 | 913 |
| Later exact output, committed single path | 926 | 1,000 | 4,429,035 | 4,168 | 521 |

The exact-output comparison uses a 4,000-unit cap so both candidates can
settle. Each transaction pays 100,000,000 shannons. The holder's existing
885,000-unit intermediate Cell remains live throughout, and the issued
intermediate supply stays at 1,000,000 units. The measured trade-off is
141 more output units for the same input, or 396 fewer input units for the
same output, with more cycles and transaction bytes in the split route.
Outputs occupy 395,300,000,000 shannons for the split and 214,900,000,000
shannons for the single path.

The Developer and Architect node runs each retain 29 cases and commit
27 transactions. All signed transaction bytes and costs match between
assurance modes, including the two preflight alternatives. Each run
checked 129 authored group admissions across its captured bundles and
matched the previous node fixture's first 21 cases. The Developer emitted
zero independent sidecars and reproduced all five new ProtocolBundle
reports from frozen sources. All seven Architect ELFs passed standalone
production verification with source verification. The Developer and
Architect node report SHA-256 hashes are
`5d1dbb5a8742fe36fdcddd96520bf1c011807f419f2fbdc5c6ef85ac6820226a`
and `0d54f31df5ae19fe1206311cc5399a2080ba74bb8b66beda7e30346f27a31d3d`.

This composition uses ordinary constant-product pool entries and their
existing witness ABI. Concentrated quotes already bind the reconstructed
tick root. Their current swap receipt separately requires a wallet-owned
funding Cell and exact wallet payout for its leg. A route across those
deployments needs a materializer that satisfies those constraints. The
constant-product builder reports that requirement when it encounters a
concentrated leg. This work required no compiler, grammar or package
resolver change.

### Mixed constant-product and concentrated routes

The SDK discovers one two-leg route over the observed constant-product
reserves and the confirmed concentrated tick index at the same CKB tip.
It re-quotes the selected legs, binds the live pool and reserve inputs,
and generates the composed-swap and concentrated-receipt witnesses from
their entry ABIs. For exact output, it works backward from the requested
payout. For exact input, each next leg must consume its predecessor's
complete output amount in the quote.

The concentrated entry's existing receipt requires a wallet-owned input
for its gross funding and an exact typed wallet output for its payout.
The trader therefore needs a live balance of the intermediate asset. The
SDK routes both reserve deltas through one signed transaction and returns
the same intermediate balance, including the required receipt payouts
and excess funds. It rejects the plan before signing when that balance
is absent. This funding condition comes from the existing swap entry and
CKB's transaction input model. Every funding coordinate refers to a
live Cell.

The SDK intent binds the required receipt separately from monetary
debits and credits. The receipt's complete Cell output and data digest
are included in the local intent commitment. Verification checks exactly
one matching owner output and rejects a substituted or missing receipt.
The receipt stays an output-only expectation. Spending a typed owner
Cell still requires an explicit debit declaration. The native compiler,
grammar, package resolver and on-chain policies required no changes.
[Mixed pool lanes](../../../examples/ckb-sdk-builder/README.md#mixed-constant-product-and-concentrated-routes)

The first mixed-route replay exposed a stale local dependency manifest.
The SDK compiled the swap package before adding the development environment
to its Position dependency. The later edit left the swap's saved lock bound
to the earlier manifest. The deployment builder now pins the environment
for all its entry packages before locking any of them. Replay continues
to reject a stale dependency digest.

Both deployments execute the same wallet-signed trade through the existing
ordinary swap receipt. Each mixed transaction includes six direct
participant code dependencies and the three pinned-node bootstrap
dependencies. The split deployment's unused funding receipt is outside
the mixed swap's dependency list. It remains available for the existing
funding operations.

| Route direction and amount mode | Input spent | Output received | Intermediate funding required | Split cycles | Unified cycles | Transaction bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Constant-product first, exact input | 11 | 8 | 10 | 3,968,868 | 4,015,318 | 6,513 |
| Constant-product first, exact output | 7 | 4 | 6 | 4,018,550 | 4,024,397 | 6,601 |
| Concentrated first, exact input | 10 | 8 | 9 | 4,030,991 | 4,029,077 | 6,601 |
| Concentrated first, exact output | 5 | 3 | 4 | 4,014,398 | 4,052,987 | 6,601 |

The live middle balance stays at 979,958 units. Each signed transaction
uses 1,627 witness bytes and pays 100,000,000 shannons. Both deployments
produce the same wallet deltas, constant-product reserves and LP supply,
concentrated price, tick, principal and fee accounting. These trades stay
within the active range. Their authenticated tick roots commit to their
respective deployment identities.

For each receipt architecture, the Developer and Architect runs matched
ELF bytes, all 14 committed signed transactions, and the missing-funding
rejection. The Architect runs independently admitted all 58 authored
Script group occurrences per architecture. The Developer runs emitted
zero independent sidecars and reproduced all eight mixed-route
ProtocolBundle reports from frozen source. All 23 Architect ELFs passed
standalone production verification with source verification.

| Receipt architecture | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Split | `f0e0840fcc2cf56ffc92d2028a1709df35cc09e45f6161e1263128a13ead538b` | `a6d301ead0b83763331ad152042f29656033826612c5eea1e230d8ebcf76d72f` |
| Unified | `485781ec3e46e4403cc33113f376ce55f804052af63ae507be51a938a42e59fe` | `a1cc86b3fd3ae95869a7e1b842099dc3f8a9826135147ba78a93635e2322f4c3` |

The existing concentrated-pool Developer lane also committed 44
transactions after the environment-pinning fix. The two-pool wallet
batch reproduced its ProtocolBundle report from frozen source. The node
report SHA-256 is
`8f6273d3660f7b62ee775f9d96f530e30d707b7883675c0dbd9f3fbc703685a2`.

### Split paths through constant-product and concentrated pools

The mixed-route SDK builder also accepts two disjoint paths through four
live pools. Each path combines the same two pool models. The quote binds
each selected predecessor and tick root to the same confirmed tip.
The settlement re-quotes all four legs, derives the existing witnesses
from their ABIs and resolves all live inputs before signing.

Each concentrated leg uses its own wallet funding input, receipt and
exact payout. The builder allocates from the largest gross request
first, so a smaller request cannot consume the only Cell that can fund
a larger one. The fixture also presents sufficient intermediate value
in a single Cell and checks that the builder refuses to reuse that input
for two receipts before signing. The wallet intent binds both receipts
and the aggregate amount limits before the wallet signs. The intermediate
wallet balance is conserved, and all four confirmed successors must
match their quotes.

The comparison uses the same confirmation, artifact and wallet admission
criteria for both receipt architectures. Pool identities and authenticated
tick roots are deployment-specific. The split search records its full
partition coverage for the fixture and the best single route, when one
can satisfy the same request. This composes existing contract policies
through the SDK and the existing compiler, grammar and package closure.
[Split route instructions](../../../examples/ckb-sdk-builder/README.md#split-paths-through-constant-product-and-concentrated-pools)

| Trade | Best single quote (input → output) | Settled split (input → output) | Live intermediate funding | Split receipt cycles | Unified receipt cycles | Transaction bytes |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Forward, exact input | 32 → 29 | 32 → 26 | 30 | 6,929,313 | 6,961,799 | 12,443 |
| Reverse, exact output | 14 → 12 | 16 → 12 | 14 | 7,055,985 | 7,077,236 | 12,663 |
| Forward, exact output | 11 → 8 | 14 → 8 | 12 | 7,044,516 | 7,085,606 | 12,663 |
| Reverse, exact input | 27 → 25 | 27 → 22 | 24 | 7,066,185 | 7,113,893 | 12,663 |
| Forward, exact output beyond one pool's liquidity | Unquotable | 62 → 56 | 60 | 7,048,361 | 7,081,562 | 12,663 |

The best single route uses less input or returns more output for the four
small requests. Splitting pays the per-leg fee and rounding costs across
four swaps. Before the fifth request, the two concentrated pools held
44 and 45 units of output principal. The split settles 42 and 14 output
units in one transaction after examining all 110 candidate pair and
partition combinations. Every split pays 100,000,000 shannons in total,
uses 3,237 witness bytes and preserves the wallet's 959,916-unit
intermediate balance.

Each deployment's Developer and Architect node runs matched all 20
signed committed transactions and the builder rejection. The runs
checked 125 authored Script group occurrences per deployment. The
Developer runs emitted zero independent sidecars and reproduced all
ten settlement reports from their frozen sources. The Architect runs
passed standalone production verification with source verification
for all 23 ELFs. The earlier single-route lane retained byte-identical
ELFs and signed transactions with the shared builder.

| Receipt architecture | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Split | `a9198746351dedac56be042a0158d853693fa9d27dc797da44b319c9948c7a51` | `3c5bd7e838512aff7fd4e1d8b770ad153ff94b11b7107fba1257d44c53e7d544` |
| Unified | `047a2e147b3d994ca375067e6b8c599eb32f70ad6294fd129a6a6f856ecb8d55` | `cdf6e9485370e69a0a3fde75fb6cd40922883049ea93ede1bd33312121168022` |

## Developer and Architect acceptance

Ordinary DeFi development uses locked-source admission for direct data-hash
Lock and Type groups. Independent artifact admission is an Architect
acceptance requirement. The Developer workflow completes frozen source
checks, SDK generation, signing and node execution using the compiled
artifact and its ABI. The executable policies, hashes, witness layout,
live Cell resolution and node admission rules apply in both modes.

| Operation | Developer workflow | Architect workflow |
| --- | --- | --- |
| Source check | `cellc check --frozen --artifact NAME --deny-fail-closed` | Add `--artifact-assurance independent`, or use `--production` |
| ELF and metadata | `cellc build --frozen --artifact NAME --deny-fail-closed --artifact-assurance compiled` | `cellc build --frozen --artifact NAME --production --artifact-assurance independent` |
| TypeScript SDK | `cellc gen-builder --frozen --artifact NAME --target typescript` or generate directly from the selected build's `--metadata` | Add `--artifact-assurance independent` when compiling source, or supply the Architect build's `--metadata` |
| Scenario runtime | `cellc test --frozen --backend ckb-vm --artifact-assurance compiled` in a package with scenario fixtures | Select `--artifact-assurance independent` to include checker and coverage evidence |
| Finance app and report replay | Run `finance_node` or `finance_fee_deployment` without an assurance flag. Replay node bundles with `cellc protocol bundle replay`. | Add `--artifact-assurance independent` and check each admitted artifact with `cellc verify-artifact --production --verify-sources` |

The node runner binds the executable, deployment and generated builder
into the same ProtocolBundle. The Rust adapter requires a digest from
trusted local source admission to materialize a compiled report. The
generated TypeScript client selects the mode from its builder identity.
External callbacks use their deployed verifier identity in both modes.

### Integration acceptance criteria

A new finance lane or a change to the shared compiler or SDK admission
path needs matching Developer and Architect node runs for the affected
settlements. Treat this as a required integration check. Run the
Developer fixture without an assurance flag and require it to finish
the full build, SDK materialization, signing and node execution path.
Its artifacts must have frozen-source admission, zero independent
sidecars and no independent receipts. Replay the recorded Developer
inputs with `cellc protocol bundle replay`. Verify the source-only CLI
path also works with a frozen lock and generates the same ELF identity,
action schema and witness ABI in both modes. The Architect run explicitly selects
`independent`. Check the lowering and source-map sidecars, require
independent receipts for every authored artifact in each ProtocolBundle,
and independently verify the deployed ELFs against their frozen sources.
Artifact-only `cellc protocol bundle check` retains its independent default.
Its explicit compiled mode requires a complete local frozen source recipe.
Production ELF verification, deployment-line admission, checked handles,
and closed roles retain their independent evidence requirements.

The current escrow CLI regression runs both source checks and SDK builds
against the same lock. A separate runtime regression executes a selected
scenario even when no `.cell` compile-only test matches its filter, comparing
ELF identity and CKB-VM step results across both assurance modes. These are
CLI and package tooling corrections. They require no grammar, ABI, lockfile
format or Script rule changes.

The fresh CKB 0.207.0 observation and escrow runs used both receipt
architectures. Each mode committed 21 transactions and recorded 15 node
dry-run rejections per architecture. Within each pair, the check compared
signed bytes, fees, cycles and Cell data. It replayed 34 Developer bundles
from their frozen sources and checked 19 Architect ELFs with standalone
production and source verification. Both generated escrow TypeScript
packages built with TypeScript 5.9.3 and passed 11 Node tests apiece. The
bounded output plan test was skipped for each package because this escrow
exposes no bounded output plan.

| Receipt architecture | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Split | `910017ba562adb4b9531cd050f9c4c98008ace94417549fcd4d7f498793fa0a6` | `b2f95f96dd5a28b3e4b17f683a366ad4390234adfbbfe69ba4d057d3789fdb76` |
| Unified | `bff3337d751b06b8c365edd3d4a2703cffe59b6fc160c917f60f29b6d2d03391` | `b14a6ac293b3c7c0aeb9f0bd87813afde2e3e1ad947d0804aff825f7d2ad9607` |

For governed-fee exports, run `cellscript-tools check-finance-fee-export`
on the Developer and Architect output directories with the matching
`cellc`. The check requires identical code, ABI, deployment parameters
and frozen contexts, recompiles each Developer entry with its frozen lock
and independently verifies each Architect ELF with its source files.
Cover the state Type and exact child routes with the same fee authority,
beneficiary, extension limits and chain.
[Governed fee export commands](../../../examples/ckb-sdk-builder/README.md#build-a-governed-fee-deployment)

For signed governed-fee transactions, run
`cellscript-tools check-finance-fee-assurance` on each pair of
`fee-treasury` and `fee-extension` runs. Use `--require-live-claims`
to check the exact indexed predecessors and successors and compare
the indexed ledger across callback routes. The gate also requires identical
signed bytes, fees, cycles, confirmed effects and verifier rejections
within each route, replays the Developer ProtocolBundles and verifies each
Architect ELF. Both lanes record their complete build inventory.
[Signed fee extension acceptance command](../../../examples/ckb-sdk-builder/README.md#extension-charges-and-rebates-on-the-pinned-node)

For the concentrated Position migration lanes, use
`cellscript-tools check-finance-migration-assurance` on the two run
directories. The check requires the expected assurance in each run, exact
ELF and signed-node evidence, per-group validation, and both the verifier
rejections and the stale-input rebuild. It replays the two Developer
settlements from locked source and runs production verification with
source verification for each Architect ELF. Run it for each receipt
architecture using the compiler recorded in the pair.
[Commands and fixtures](../../../examples/ckb-sdk-builder/README.md#atomic-concentrated-position-migration)

For mixed-pool routes, run `cellscript-tools check-finance-route-assurance`
over the four split and unified run directories for either route fixture.
It requires each direction and amount mode, the rejection before
signing, byte-identical transactions and node measurements within
each deployment, and the
same settlement amounts and state across the two deployments. It replays
the Developer routes and independently verifies every Architect ELF
for each architecture.
[Mixed route acceptance command](../../../examples/ckb-sdk-builder/README.md#mixed-constant-product-and-concentrated-routes)

For automatic tick recovery, use `cellscript-tools check-finance-tick-recovery`
on each concentrated lane's paired runs. It compares the signed cases
and the cold and restored quotes, including rejected cache candidates
and recovery across rollback and re-inclusion. Add
`--require-position-fee-quotes` to check all four collections, their
exact predecessors and successors, remaining fees and freshness. Run
the check with `--require-price-policy` to compare historical limits and
the signed swap receipts for each receipt architecture. Use
`--require-price-checkpoints` to include that check and require the
authenticated prefix recovery and bounded wallet replay evidence.
[Tick recovery acceptance command](../../../examples/ckb-sdk-builder/README.md#comparing-the-range-receipt-types)

For the on-chain price observation page, run
`cellscript-tools check-finance-observation-assurance` over both
receipt architectures in both modes. The check binds both sets of four
pages to the signed outputs, common pool predecessors and HeaderDeps.
It verifies the intervals, cumulative values and page rejections. It
also binds the external escrow releases to the actual live Page and
pool dependencies, their windows and resulting native payments, and
checks the stale-window refund. It replays Developer ProtocolBundles
and independently checks each Architect ELF with its frozen sources.
[Observation page acceptance command](../../../examples/ckb-sdk-builder/README.md#authenticated-price-observation-pages)

For the direct, child and Type receipt inventory deliveries, use
`cellscript-tools check-finance-inventory-assurance` on the paired runs.
It compares each authenticated quote and signed settlement against its
counterpart and checks the common financial ledger across deliveries.
[Inventory acceptance command](../../../examples/ckb-sdk-builder/README.md#alternate-curve-inventory-settlement)

Use the same SDK application, compiler, chain configuration, signers,
fixture parameters and transaction rules in each run. Require byte-for-byte
ELF and signed-transaction equality for the same deployment, the same
fees and cycles, and matching rejection and stale-input outcomes. Compare
separate financial architectures on their authenticated settlement
results with those same requirements. Their deployment identities can
differ when they use different code. Independent deployment commitments
and any production assurance policy remain explicit acceptance inputs.

### Governed fee export acceptance

The paired exports used the pinned private chain's genesis with matching
governor, beneficiary, protocol share and extension limits within each pair.
The Developer replay reproduced each ELF byte for byte from its locked
source and matched the entry and Cell codec metadata. The Architect checks
verified each complete machine bundle against its exported sources.

| Route | Developer frozen-source replays | Architect production-verified ELFs | Architect sidecar bytes |
| --- | ---: | ---: | ---: |
| State Type with protocol treasury | 9 | 9 | 8,291,832 |
| State Type with extension treasury | 11 | 11 | 10,374,762 |
| Exact child with extension treasury | 12 | 12 | 10,642,942 |

The acceptance command rejected a Developer export containing an unexpected
source map. The production verifier rejected a Developer ELF whose ordinary
source and artifact bindings passed. The assurance split and inventory fix
are SDK and acceptance-tool changes. The compiler, grammar, resolver and
lockfile required no changes for these pairs.

### Paired node acceptance

The recorded integration comparisons used CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea`, matching pinned SDK and
compiler binaries within each pair, and fresh nodes with the same genesis. Signed transaction
bytes, raw and signed hashes, fee and cycle counts, input observations and
rejection reasons matched. The evidence schemas intentionally produce
different ProtocolBundle report digests. Confirmation block hashes belong
to their respective disposable node runs.

| Paired lane | Committed transactions | Verifier rejections | Stale input rejections | Byte-identical ELFs per run | Architect sidecar bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Liquidity migration | 18 | 6 | 1 | 7 | 6,454,505 |
| Authorized pool policy migration | 17 | 6 | 1 | 9 | 16,190,783 |
| Atomic concentrated Position migration, skip | 16 | 4 | 1 | 10 | 24,310,554 |
| Concentrated Position migration, split swap and funding receipts | 16 | 4 | 1 | 10 | 24,339,924 |
| Concentrated Position migration, one swap and funding receipt | 16 | 4 | 1 | 9 | 22,273,142 |
| Concentrated settlement, two receipt Types | 44 | 0 | 0 | 7 | 14,054,843 |
| Concentrated settlement, one receipt Type | 43 | 0 | 0 | 6 | 12,088,523 |
| Dual-mandate batch intent | 20 | 10 | 1 | 8 | 8,073,999 |
| Fee extension, both callback routes | 32 | 12 | 0 | 17 | 20,691,921 |
| Fee extension, paired gate with complete artifact inventory | 32 | 12 | 0 | 17 | 22,328,110 |

The fee extension gate compared both modes on 32 commits, 12 signed
verifier rejections and 18 matched observations. It replayed 22 Developer
ProtocolBundles covering 152 authored Script-group admissions and checked
all 17 Architect ELFs with the standalone production verifier and their
frozen sources. The Developer report SHA-256 is
`946748a010c462dacb94d26e310ade5a69573c8aebc91ececcf251e4e84fc9d2`.
The Architect report SHA-256 is
`d5e61d53b8dfa219c12b3eb43ea94d6d28c2bb3399c8b2b6acff284d2e114afe`.

Every bundled artifact in the Developer runs had source admission and
all runs emitted zero independent sidecars. The Architect runs
independently admitted every authored artifact. The original three paired
lanes also passed standalone verification for all 32 Architect ELFs with
`cellc verify-artifact --production --verify-sources` over the frozen
source. Replaying a captured developer batch input with
`cellc protocol bundle check --artifact-assurance compiled` reproduced
its admission digest. The paired signed regression asserts identical
packed transaction bytes and CKB-VM cycles through both Rust SDK paths.
The generated TypeScript packages passed their build and ProtocolBundle
runtime tests in both modes.

| Lane | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Liquidity migration | `64feb6188fdfa9092075a17bffc74778d1cfe475223f3342e437c6a905efbf26` | `8b916c36fd28d63396dfe646c44f67d92bae95a082255af8f5ab06a673fbcd9d` |
| Authorized pool policy migration | `a48e11b1c2ba2d03a49502b4065972182df2d2e68b618b34d8d188009074bc96` | `0137950ae2aaa4bd7a29b151091c2d33fef297593caca0e471643a5296eba936` |
| Atomic concentrated Position migration, skip | `7c388e1c8a2b799cbfaacad3c58e38585c1f5f39a476cd5c5155ed3eb58af406` | `fa600b32671d6998f6500439b79dbb667caf9b94f48ac4c8f2a509e22dd90975` |
| Concentrated Position migration, split receipts | `61590ada03fac766f8d6dd05873ba9b665a66f3acec29472b6eb614cb5378664` | `60d5e64ab81f6813e9fa8567c80b2f907d32c2b69b3e0de755a48a6833318d1e` |
| Concentrated Position migration, single receipt | `8dd34fb41c3714f4c30b7253bff06653d40bb5d8d6e0a0c538d8b539d90065e6` | `d736eacf0ef596fdf23dbd39262031a42e6ab850f29b719e380c6cec2355417b` |
| Concentrated settlement, two receipt Types | `f7d0ad5e340ef7389c421a0efa585a679eef72bbcceecbecaf9df4525fbe7987` | `caf6f68b8d9b88e28ec46c7becb2dfc181aa1ff08d2700550b7950fbf39e3048` |
| Concentrated settlement, one receipt Type | `58fc286e531b09e2a2f234aea6b001ddcb7b15cddb52d27c0c02d20b4cab5b77` | `3033818121c78189c2b193a01fe2807f36644e7ddcd300ec4a55f438584096e9` |
| Dual-mandate batch intent | `e2adccf65b20a5f77d15b86227e8e04828aedd5230b783db3c7e515c68b14ca8` | `9d8c88426f7771bdcc1c95169d4b19891aa4e4c99fab5458f6e565df4966c384` |
| Fee extension | `7af00ffcd7b64ec39e22c900ddeb3de096dce71e5bacdb045e9c40c6b7089de6` | `4b44951d2f1c716deac1cda41b631190f7aea134b5befa0a96937e763eaf68ea` |

The developer default also ran the delegated native Claim and signed
Position lanes with no independent sidecars. The native Claim run committed
19 transactions and recorded 15 verifier rejections. The Position run
committed 18 transactions and recorded nine verifier rejections. The report
SHA-256 digests are
`83b7505a25e09b467a055dccba1d497ff8a94ec80bd015751d60c2cbbbda4ebe`
and `163e29d01c48d7e4dd9670f08b9653b75966321de8feeba80b015cbd017a8156`,
respectively.

The compiler now collects machine evidence only when the requested artifact
needs it. Both modes share the executable pipeline. The compiler cache and
build plans distinguish their output inventories. Frozen package identity
uses the existing resolver and lock format. The grammar and on-chain
protocol sources required no changes for this integration.
[Run both modes](../../../examples/ckb-sdk-builder/README.md#disposable-financial-node-example)

### Reusing independent artifact checks across transactions

The Architect runner keeps a `ProtocolBundleVerifier` for each node run.
The verifier reuses the standalone machine report only for the same ELF,
metadata, lowering record and source-map bytes under a fixed checker policy.
It reads each confined artifact again and checks the group-specific ABI,
Script and CellDep identity, builder and transaction against the current
inputs. The Developer path uses locked-source admission. This tooling
change leaves the receipt designs and their on-chain rules intact.
[ProtocolBundle verifier contract](../../CELLSCRIPT_PROTOCOL_BUNDLE.md#boundary)

The pinned-node comparison used the previous runner at `aa0ed46bc` and the
revised runner against the same fixture and node. Timings include artifact
checking, packing and live input and dependency resolution for the named
transaction. Each row records one node run per implementation. Both
architectures again matched across Developer and Architect in ELF bytes,
signed transaction bytes, fees, cycles, four verifier rejections and one
stale rejection. Each run committed 16 transactions. The two receipt
architectures produced the same authenticated settlement amounts.

The skip lane also passed both node runs with the same 16 commits,
four verifier rejections and one stale-input rejection. The three paired
acceptance checks reproduced all six Developer settlement reports from
frozen source and verified all 29 Architect ELFs with the standalone
production checker and source verification. These are the SHA-256 hashes
of the paired node reports for this revision.

| Position migration lane | Developer report | Architect report |
| --- | --- | --- |
| Skip | `4c7dafdaecb73e2374d41a25ba3ce5d1a4a716b17332ecab94340ff3bb3c5f77` | `e6bd3cb90993f5e40635d3a1fdf30a3774fc9366eaf979d7d18eb40bdcd05ace` |
| Split receipts | `573a0448bdf20598d3c17d2e3cd36891ab1f4d436e95916c61e1657c5545cb8b` | `3ca31211e7f0c5ee9828fd0a1732eaf6ca480d165073613585539bfa50d92baf` |
| Unified receipt | `36cb680207a931ebbed52a70b6b3f710a6b60fa2a446d9c99bca44c1327e63e7` | `e34d5634cb11cb39c86f366dc0f5af8871b2765e85f26a2a0c5c315bbb62b575` |

| Architect transaction | Previous runner (s) | Reused independent checks (s) |
| --- | ---: | ---: |
| Split receipt, partial migration | 75.38 | 11.10 |
| Split receipt, full exit | 75.93 | 10.81 |
| Unified receipt, partial migration | 75.71 | 10.19 |
| Unified receipt, full exit | 78.26 | 10.23 |

Rebuilding in a different frozen-source directory changes source provenance,
metadata and bundle hashes. A repeated-call benchmark used the same captured
partial and full-exit manifests for each runner to keep provenance and
artifact bytes fixed. Both runs produced byte-identical ProtocolBundle
reports for both inputs. The table gives medians from two runs of the
unoptimized Rust builds on one Ryzen 9 7950X3D host. The benchmark times
only the two API calls and starts each pair with a fresh verifier.

| Receipt architecture | Stateless first call (s) | Stateless second call (s) | Reusable first call (s) | Reusable second call (s) |
| --- | ---: | ---: | ---: | ---: |
| Split | 79.64 | 77.76 | 84.37 | 10.88 |
| Unified | 80.31 | 80.79 | 86.08 | 9.80 |

The first reusable call incurs the cost of hashing its inputs. The
second reuses the machine report for each shared artifact. The receipt
choice determines on-chain execution costs. The verifier reuse affects
local admission time.

### Replaying multiple Developer transactions from locked sources

The live SDK already retains a frozen build within each node run. The
Developer CLI now shares successful compilations between groups and
between transaction manifests in one `protocol bundle replay` invocation.
The key includes the canonical package path, environment and exact entry.
On reuse, the compiler captures the complete source and lock closure and
compares it to the frozen context and package-owner paths of the build.
Each group still validates its own artifact, ABI, builder and deployment.
The command returns the existing compiled reports in input order.
[Replay command](../../CELLSCRIPT_PROTOCOL_BUNDLE.md#developer-admission-from-locked-source)

The skip, split and unified fixtures used 12, 14 and 13 authored groups
per transaction, respectively. Each transaction selected five builds
already needed by another group. Sharing work within a single manifest
removed those builds. The small repeated scripts contributed little to
the wall time of a large transaction. Sharing work across the partial
migration and full exit also reuses the larger unique compilations.
This is a package compiler and CLI improvement. The receipt architecture,
grammar, lockfile format and resolution policies keep their current rules.

These measurements use the same captured partial-migration and full-exit
manifests from the preceding node runs. The baseline is the sum of two
`protocol bundle check --artifact-assurance compiled` invocations at
`60345dbde`. The new column is the median of two `protocol bundle replay`
invocations that each take both inputs. The builds used the unoptimized
Rust profile on one Ryzen 9 7950X3D host, with the processes for each lane
pinned to cores that share the same last-level cache. All six reports
matched their archived Developer reports, including the admission digests.

| Position migration lane | Separate replay processes (s) | One replay process (s) |
| --- | ---: | ---: |
| Skip | 84.87 | 44.10 |
| Split receipts | 198.26 | 102.15 |
| Unified receipt | 150.23 | 79.48 |

A fresh split-receipt node pair committed 16 identical signed transactions
under both assurance modes, with matching fees, cycles, four verifier
rejections and one stale-input rejection. The Architect's ten ELFs passed
standalone production checking with source verification. The new command
also reproduced both of the fresh Developer settlement reports. It
rejected a substituted artifact claim in the second manifest after a valid
first manifest. The Developer and Architect node report SHA-256 hashes are
`509b8e14524fa71b9a16144351efdf388e9e59484d9b4cfe601efa0c8cf463c1`
and `da06971459851267242d3ac0a53f9f878d6f07d6bf8b6cdc0408ead80714b4de`.

### Compiler limits exposed by ordered Position composition

The combined Claim and Position corpus exposed two distinct file limits.
The Claim artifact's 4,391,298-byte lowering record exceeded the independent
checker's 4,194,304-byte limit. Lossless indexing of contiguous machine ranges
and repeated block digests reduced the same record to 3,947,207 bytes. The
decoded block identities, scopes, ranges and digests are each checked against
the same ELF and typed program.

The Claim bundle also exceeded the checked interface projection limit with
4,251,678 bytes of dense metadata. The compiler now compacts operation and
operand rows for oversized metadata files. The same frozen Claim build
produced 3,870,723 bytes. The checker restores the rows and compares the same
typed-semantic identity and bindings before admission. The file budgets and
verification requirements are shared with earlier bundles.
[Verified artifact boundary](../../CELLSCRIPT_VERIFIED_ARTIFACT_BOUNDARY.md)

These changes are general encoding fixes. They apply to both pool receipt
architectures and preserve their executable settlement checks. The integration
comparison still measures partitioned curve and funding verification against
complete replay with the same signed operations and state transitions.

### Signed Claim, wallet and Position settlement

Mode 75 adds two authenticated Position lanes to the four-wallet, two-pool
ledger. The signed fixture starts by withdrawing 2,000 units of liquidity,
redeems a Claim, swaps against the reduced active liquidity and delegates
the purchased asset to the second owner. After both swaps it adds 400
units to each Position. Each funding row proves the tick root change and
posts the exact principal between its owner's wallet and the selected pool.
The spent Position Cells and their final successors bind the owner, range,
capacity and exact deployment. Confirmed history replay reconstructs both
tick indexes from the ordered proof suffix.

Both Developer runs used the default assurance and committed 18 transactions.
Each rejected six signed variants covering future credit, peer receipt data,
peer curve state, Claim residual, funding principal and the Position
successor. They reported the same two closing liquidities of 5,400 and
7,400, the same wallet and reserve postings and the same Claim redemptions.
The Architect runs committed the same signed bytes and rejected the same
six candidates for each architecture. The comparison reconciled the
wallets, Claims, Positions and reserve postings from the signed
transactions. It reproduced 11 Developer admissions from frozen sources
and independently verified all eight deployed Architect ELFs per route
with source checking. Both Developer runs used the default without
independent sidecars.

| Receipt checks in both assurance modes | CKB cycles | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Partitioned curve and funding proofs | 17,059,012 | 18,121 | 8,624 |
| Complete curve and funding replay per receipt | 19,755,629 | 18,121 | 8,624 |

Partitioned checking reduced CKB cycles by 13.65% in this fixture. This
comparison holds the transaction obligations and proof data fixed. The
ordered Position ELF is 108,152 bytes. Its fixture allows 108 KiB for the
entry that handles ordered funding and retains the 104 KiB limit for the
ordinary entry.

| Position batch route | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Partitioned | `4c840955c86cb08c935f3cd9d8275f857e460dcfaf567f350f8ba158239769aa` | `d84e17439dfbaca18e9880b9eeade294b1109675d04c7ee10a68a712d2b3a28c` |
| Complete replay | `6b2b537fecd25cff286e356771b1c3443252f6684076ff1c4a1cf1491087c72c` | `95101afb35bb30ad1e2fd4e470e28c480caf4880c7944cb2bd1912b90a351eb2` |

### Live multi-pool ledger quotes

The two-pool builder now observes both authenticated tick indexes after
wallet and Claim funding. The SDK reads both pool and reserve sets,
each owner's funding Cells, the live Claim tickets and physical backing,
and the exact Position records. It derives the opening ledger from these
Cells and builds the existing bounded transcript. The quote retains
the complete input order, executable OutPoints and witness bytes.
The signer checks those bindings and resolves the observed Cells again.

These private-node runs advanced the tip after the first quote, checked
that freshness returned a tip change and re-quoted the original command
sequence. The fixture keeps the inputs and previous economic state, so
the refreshed transcript has the same witness bytes. It signs at the new
tip. The paired evidence checker recovers program OutPoints from the
committed deployments and binds the quote to the signed inputs, tick
roots and tape. Confirmed reference heights precede settlement.

This covers wallets alone, backed Claim redemption and Position
withdrawal and funding in the same ledger. Partitioned checking verifies
each market's proofs in its own receipt. Complete replay checks all
markets in each receipt under the same funding, signatures and
settlement obligations. Both paths use the existing compiler, grammar,
ABI and package contracts.

| Funding used in the batch | Partitioned CKB cycles | Complete replay CKB cycles | Cycle reduction | Signed bytes per transaction | Witness bytes per transaction |
| --- | ---: | ---: | ---: | ---: | ---: |
| Wallets | 10,836,894 | 11,986,918 | 9.59% | 11,924 | 5,062 |
| Wallets and Claims | 14,277,803 | 15,410,763 | 7.35% | 13,963 | 5,310 |
| Wallets, Claims and Positions | 17,059,012 | 19,755,629 | 13.65% | 18,121 | 8,624 |

The measured cycle reduction comes from the placement of curve and
funding verification. Both receipt architectures carry the same proof
data and enforce the same settlement obligations within each funding
profile. The stale quote check exercises the SDK's confirmed tip binding.

All twelve pinned-node runs refreshed their quotes before signing.
Wallet quotes moved from height 416 to 417, Claim quotes from 558 to
559, and Position quotes from 566 to 567. The Developer and Architect
runs signed identical bytes within each pair. Across both receipt
architectures, the checker reproduced 58 Developer ProtocolBundles from
frozen sources and independently verified 46 Architect ELFs with source
checking. It rejected an altered tape hash and a report that reused the
refreshed block hash for the stale Architect quote.

| Funding and receipt architecture | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Wallets, partitioned | `7f6749734ea21d8026be4965e3df425483989f3833cd42d8c23eb088f11271cc` | `85d7dfa8a3138427f9375df39494224487ba6467c96fd6dcb02c9cf49dfca947` |
| Wallets, complete replay | `2378824ec6cc32683e9b20fbb5706e5f48c61a703f8b4e9011cb3af567b4c848` | `f0b828d37646f6beacdc4712509d9394d70327194b53e8ef0ccdba3e4eb48c91` |
| Wallets and Claims, partitioned | `cffbf4c77005abbbe05e851c29ac090d5232a63ca1b34c0e51dbcd1ac39f141c` | `9bea2d679075e1e700b49574aabba9860576c96dc0707ce7cfe554bdb9480180` |
| Wallets and Claims, complete replay | `55900dbc4988e6b921abefd7cc75fb4225faa359d64c230eb515848230a1554e` | `20766b14297f4afc4ae2c6c80b720c3716f7da7891e7ca5696378298b062421b` |
| Wallets, Claims and Positions, partitioned | `ede21612d49b5dd1f7d98dab8ee962b14f5b0eee6e6c0ff7914241f79f7e59c2` | `c6336b91bf5ba6b9b6542d02b07e78e2cdf35fb40861a310f5f1bc2719dc0769` |
| Wallets, Claims and Positions, complete replay | `76f9a4075529f5679b7af1a05af60099e6b1df0c7501295eb1705d96d07db4d3` | `bed4c74ef831182a6c922119bc165e1dd389453815cfe9857e713ccb9f4ff8d1` |

[Live ledger quote API](../../../examples/finance_client/concentrated_multi_batch_quotes.rs) · [Matched node commands](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Ordered Position settlement after a live pool replacement

A separately funded donor commits 7 units of the first pool's first
asset and 11 units of its second asset after the wallet has obtained
its quote. The donation consumes the prior state and both reserve Cells.
It adds active Position fee inventory and growth. Price, principal and
tick root match across the two quotes.

The SDK rebuilds the same eight commands against the confirmed pool
successor. Both Claims, both Positions, the wallet and fee inputs,
and all executable dependencies retain their original bindings.
The donation changes the fee accrual encoded in the first Position's
funding proof. The builder rejects the retired tape before calling
the signers on the rebuilt transaction. On-chain settlement uses the
existing pool, receipt and Position programs.

The paired checker traces the replacement from the signed donation to
the rebuilt settlement. It checks the donor's asset debits and
separate fee input, and verifies that both tapes encode the same ordered
commands and amount bounds. It computes Q64 growth and the first
Position's fees and fractional accrual from the signed opening state.
Both receipt designs are evaluated on the same replacement and
settlement obligations. With 7,000 units of active liquidity at the
donation, the first Position accrues 6 and 10 whole fee units before
the withdrawal and retains both fractional remainders. Its final
funding record holds 7 and 10 whole fee units after the swap. The
Positions close the batch with 5,400 and 7,400 units of liquidity.

| Receipt verification | Settlement cycles | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Partitioned curve and funding proofs | 17,065,443 | 18,121 | 8,624 |
| Complete curve and funding replay | 19,827,878 | 18,121 | 8,624 |

Partitioning reduced settlement cycles by 13.93%. The pinned node runs
each committed 20 transactions and rejected six signed candidates on
CKB revision `f7fa4436737756f97a24e254f22c13a36316ecea`. Both assurance
modes signed identical bytes within each receipt design. The paired
comparison passed 26 frozen-source replays and independently verified
16 deployed ELFs across the two designs. The original quote was at
height 568 and the rebuilt quote was at 571, where the donation
committed. The checker rejected edited archives that changed the
retired withdrawal or moved the retired quote before funding. The
earlier tip-only Position archives pass the same paired check. This
profile uses the existing compiler, grammar, ABI and locked package
resolution.

| Receipt design | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Partitioned | `c4a66e0d93f2142fa580b07e5d46004a7080e1386a0ac747194530d49375ec8e` | `7e0be60a339020ad2ef80fa713b909a99469bad9128048e55d35fbfde038f961` |
| Complete replay | `7aace1c6d5e94928e23a3f28eb021c152aae84096ac667e1665d802f04b558ec` | `839eadc3e72a5b93095f43a87a790c0d845da5eba6fdd8c5e81363128a07770b` |

[Run the paired Position recovery comparison](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Key-based concentrated pool discovery

The FIN-27 SDK can find confirmed concentrated pools from the complete
admitted keys and the deployed pool Type code. The shared Cell index
records the live PoolState Cells. A bounded walk of the selected branch
recovers the exact creation transactions and derives each origin-bound
pool Type from its seed input, output slot and key. The catalog checks
each live reserve against its corresponding asset, Lock, sibling OutPoint
and balance. It rechecks the tip and Cell bytes before returning.

The Position fixture runs the same tick replay and settlement planner
with discovery and with explicit origins. At both tips it compares the
predecessors, executable dependencies, tick roots, ordered tape and final
wallet balances. It submits the catalog-based quote. The archive checker
derives the pool Types from the signed creation transactions and ties both
observations to the exact committed state and reserve predecessors.

Discovery removes the caller's need to supply creation coordinates. Its
cost includes a shared Cell index and a bounded origin lookup. The index
resumes from a confirmed checkpoint when the donation replaces one pool.
In this comparison the origin lookup walked the selected branch to the
oldest matching creation on each call. An application with known, older
origins can start tick replay directly. The catalog uses the existing
compiler metadata, source grammar, ABI and locked packages.

The cold index at height 568 fetched 569 blocks. The recovery at height
571 fetched three blocks. The separate origin lookup read 31 and 34
blocks, respectively, and recovered the same creations at heights 538
and 541. The explicit-origin path skips those discovery reads. All four
catalog-based settlements matched the signed bytes from the earlier
runs that supplied the origins directly. They committed 20 transactions
and rejected six signed dry-run candidates per run. The ordered settlement
measured 17,065,443 cycles for partitioned verification and 19,827,878
cycles for complete replay. Both used 18,121 signed bytes and 8,624 witness
bytes. The checker rejected archived copies with a substituted live
predecessor, a wrong recovery height, or a shortened origin scan.
The earlier explicit-origin archives passed the updated paired checker
under both receipt designs. A second four-run catalog set reproduced the
signed bytes and scan counts after the initial run directory was removed.
The replacement archives passed 26 frozen-source replays and independent
production verification of 16 deployed ELFs across the two receipt designs.

| Receipt design | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Partitioned | `1503d2706deb647e926a3f2d12ef5cd303e064073b1045474713625fadb91d0c` | `0c4b8f3255c5fe8a36507cc2dbf480c4a147de381505b4fdbc7a4a9b9d640fa1` |
| Complete replay | `b2a8dc7c2b43a6f6f16113d80acc28037687d2474f2a67ee7ed2b84962e60607` | `41e3b56f3a692c2e08b7003f18b1682711f338563b7e9a273a0de5e2fb465229` |

[SDK catalog interface](../../../examples/finance_client/README.md#discover-concentrated-pools-by-key)

### Catalog origin reuse across a chain reorganization

The catalog refresh matches exact retained block coordinates in the
previous and selected branch indexes. It reuses a creation record when
the creation is at or below their newest retained common block and the
current pool key, Type and Lock match. Origins outside that proof use the
bounded branch walk. The new snapshot still reconstructs live state,
checks both reserve Cells, and checks its tip before returning.

The two-pool Position fixture commits a donation, rewinds to the
pre-donation tip, and re-includes the byte-identical donation on a different
branch. It observes the original predecessors on rollback, invalidates
the orphaned quote, and compares the full origin scan and reused origins
at each tip. The two paths agree on pool provenance, reserve predecessors,
tick roots, settlement tape and wallet balances.

| Tip in the test | Index block reads | Full origin scan | Origin reads with reuse |
| --- | ---: | ---: | ---: |
| Initial, height 568 | 569 | 31 | Cold discovery |
| Donation on the first branch, height 571 | 3 | 34 | 0 |
| Rollback to height 568 | 0 | 31 | 0 |
| Donation on the replacement branch, height 572 | 4 | 35 | 0 |

The read counts separate shared Cell index replay from the origin lookup.
They measure origin discovery work. The four runs on CKB 0.207.0, commit
`f7fa4436737756f97a24e254f22c13a36316ecea`, each recorded 20 canonical
commitments and six dry-run rejections. Both receipt designs produced the
same deployed ELFs and final signed settlement bytes as their prior
catalog runs. Partitioned verification consumed 17,065,443 cycles and
complete replay consumed 19,827,878 cycles. Each settlement contained
18,121 signed bytes, including 8,624 witness bytes. The fixture ceilings
remained 28,000,000 cycles, 20,480 signed bytes and 13,312 witness bytes.
The paired checker completed 26 frozen-source replays and independently
verified 16 deployed ELFs. The solvency checker reconciled 20 committed
balance sheets and six non-advancing rejections per design. The archive
checker rejected missing reorganization evidence, a substituted orphan
block, shortened scan counts and a substituted rollback predecessor.
The preceding full-scan node archives also passed the updated paired
checker. This change uses the existing compiler, grammar, ABI, and
package resolution contract.

| Receipt design | Developer node report SHA-256 | Architect node report SHA-256 |
| --- | --- | --- |
| Partitioned | `44701f705bb82f7d190a5f55c2724b13ec05840ea19e97ae133d33a53e414794` | `be09feee6db5f29c811827e2569c0ca1dcd09b61fba6f1aebefc717369c34461` |
| Complete replay | `f606b2cf9be66342e00f78d88b9633c6178509da855e75c398fd1b1b5719b25c` | `a02e2b19dfac81cee2f78620a42b7abf2012d33923d778a6c3deff0bed9e4cca` |

The solvency report SHA-256 digests are
`5bfa5a51df60acef655cfc2ef8afeb84c3cebb3284552445e19083dd9204cc95`
for partitioned verification and
`5644ae45f13ba8b9496e03bb373f96cb2ae854789b6fc44df6cb4eb3258a2a95`
for complete replay.
[Node commands](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Deployment constants for exact lifecycle callbacks

The lifecycle deployment needs two immutable child code hashes. The
trusted IPC adapter already requires each hash to be known at compile time
and match a declaration in `Cell.toml`. The compiler previously folded
`Hash::from_bytes` for a direct byte literal and materialized the same
bytes at runtime when they came from a named constant. A deployment
therefore had to insert byte literals into its verifier source.

The lowering now folds an already resolved 32-byte constant to the same
Hash operand as a literal. The named-constant and literal builds emit
identical ELFs in the trusted child test. Runtime-supplied hashes are
still rejected and both forms require the same exact manifest binding.
This is a general code-generation correction. It lets deployment tooling
write named pins while the lifecycle verifier remains tracked source.

### Pinned-node check-only lifecycle

The node deploys the tracked lifecycle Pool Lock, the exact Hook State
Type and its holding Lock. In the child route it also deploys the two
callback ELFs pinned by the Pool Lock. Both routes consume and replace
the same logical Hook Cell across initialization, liquidity changes,
swaps and donation. The fixture uses two independently signing wallets.

All four runs committed eight lifecycle transitions and five setup
transactions. Each rejected 16 signed candidates covering omission of
the mandatory Hook Cell and reversed phase commitments for every operation.
The closing reserves were 111,995 A and 540,128 B, the LP supply was
244,966 and the Hook counter was eight. The Hook Cell occupied 186 CKB.
The comparison decoded the committed transitions and matched both routes'
wallet and pool postings. It replayed eight Developer admissions from
frozen source per route. Standalone production verification with source
checking passed for all nine state Type ELFs and eleven exact child ELFs.

| Operation | Exact child cycles | State Type cycles | Exact child signed bytes | State Type signed bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Initialize | 3,383,475 | 3,127,822 | 3,624 | 3,550 | 373 |
| Add liquidity | 3,568,112 | 3,308,163 | 3,478 | 3,404 | 357 |
| A-for-B exact input | 3,475,095 | 3,215,076 | 3,176 | 3,102 | 337 |
| B-for-A exact input | 3,470,878 | 3,197,746 | 3,176 | 3,102 | 337 |
| A-for-B exact output | 3,399,045 | 3,136,751 | 3,176 | 3,102 | 337 |
| B-for-A exact output | 3,439,001 | 3,166,175 | 3,176 | 3,102 | 337 |
| Donate | 3,446,864 | 3,184,486 | 3,176 | 3,102 | 337 |
| Remove liquidity | 3,553,069 | 3,296,376 | 3,434 | 3,360 | 357 |

The two routes share the same state ownership and callback predicates.
The state Type saves two CellDeps and 74 signed bytes, and its observed
cycle savings range from 255,653 to 273,132 per operation. The comparison
uses the node's mempool cycle count and checks it against the estimate.

| Lifecycle route | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| Exact children | `e0a2fd0addbd36437cff7078b44993c4d61a11157923ac3d49b78c627f6d7f67` | `978cd1d1ad09858792b2bab99aafaf8c745b926e87ce64f35324cb035b28b153` |
| State Type | `fca8146c419f04e123b41c572a2e04c8a14e6825476973263929e9d8f48c86f1` | `0446a35d06175bcd29424f66d35ec114500d6af6219ed5cce259e160ec17e382` |

### Permissioned inventory return deltas

The inventory curve has a separate version 2 deployment with four
explicit result permissions. Before-swap returns settle on the sold asset.
After-swap returns settle on the bought asset. Post-add and post-remove
returns accompany the signed stock movement. The same live extension
vaults fund the rebates and receive the charges. The exact-output amount
specifies the final wallet receipt after both effects. The input budget
and output floor are checked against the signed order.

Each assurance run on the pinned node committed 21 settlement operations
across direct, exact-child and receipt Type delivery, together with 30
funding and setup transactions. Each rejected 26 correctly signed
candidates. The fixture exercises all four amount and direction combinations
and both stock changes. Every route rejects a missing grant for each of
the four result classes, a grant whose callback flag is absent, conflicting
signs, an omitted after-swap charge and a swap return applied to stock.
The child and receipt routes also reject substituted callback evidence.

The three deliveries finish with 170 A and 93 B in principal, LP fees
of 6 A and 2 B, protocol fees of 1 A and zero B, and extension backing of
9 A and 3 B. A separately funded check-only pool admits the same curve
with zero returns. The independent comparison enumerated the discrete
prices and reconstructed the wallet, vault and fee postings from the
signed Cells. It matched the three delivery paths, replayed all 27
Developer frozen-source admissions and independently verified the nine
Architect ELFs and their sources.

| Result delivery | Node cycles across the seven settlements | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Direct | 3,674,014 to 3,784,352 | 4,576 | 662 |
| Exact child | 3,789,328 to 3,879,283 | 4,650 | 662 |
| Receipt Type | 3,761,389 to 3,854,724 | 4,981 | 678 |

The receipt carries a separate 239 CKB Cell. The child transports the
result within the VM and requires the same signed ledger closure. The
direct baseline shares the same curve and permission checks.
[Wire and permission contract](../../../examples/finance/inventory-settlement/README.md#version-2-returned-deltas)

The Developer report SHA-256 is
`4eeceb3709aa4f2aa9799d693847520fb349f0754ab7ab4791f5984829d75195`.
The Architect report SHA-256 is
`021e606ea97e3265c32d35721f29597df75ccea66c2de1539912d7a10de08581`.

### Shared inventory LP acceptance

The version 3 deployment separates transferable LP ownership from the
curve's sold-unit liability. Shares cover unsold B and two LP fee vaults.
The discrete curve keeps all A principal to buy back sold units through
the existing swap path. Genesis permanently locks 1,000 shares. A second
provider signs a 45,000-share purchase funded from its own Cells. The
provider contributes 43 B of stock, 2 A and 1 B of accrued fee backing,
and a 3 B post-add extension charge. It transfers 5,000 shares and
redeems the other 40,000. The redemption returns 37 B of stock, 1 A of
fees, a 3 B funded extension rebate and the spent share Cell's capacity.
All three routes close with 95,000 shares outstanding, 135 A of
sold-unit backing and 91 B of unsold stock.

Each assurance run commits 33 transactions. These include three funded
geneses, two swaps and three LP actions per route, and 15 deployment
and funding transactions. Each also rejects 12 signed candidates covering
excess issuance, fee dilution, transfer inflation and withdrawal of sold
inventory backing. The matched gate reconstructs the signed ledger and
share lineage, replays all 18 frozen Developer bundles and independently
verifies the 11 Architect ELFs against their locked sources.

| Result delivery | Mint cycles | Redeem cycles | Mint signed bytes | Redeem signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Direct | 3,846,179 | 3,833,669 | 5,004 | 4,883 |
| Exact child | 3,946,219 | 3,921,505 | 5,078 | 4,957 |
| Receipt Type | 3,907,512 | 3,925,353 | 5,409 | 5,288 |

The exact child transports the result within the VM. The receipt
publishes the pool- and operation-bound result in a separate 239 CKB Cell.
Both use the same signed amounts, extension permissions, share group,
reserve checks and fee postings as direct evaluation. The share contract
is an accounting and custody extension. The choice of result delivery
affects the execution and storage costs shown above.
[Version 3 wire and accounting contract](../../../examples/finance/inventory-settlement/README.md#version-3-shared-inventory-liquidity)

The receipt deployment exposed a call-bound specialization defect.
The compiler removed the range branch from a surviving checked
narrowing move, so the standalone checker could not reconstruct the
conversion. The optimizer now preserves the executable range evidence.
The compiler regression builds the same ELF with both assurance
settings and checks the independent sidecars. The deployment generator
computes variable role counts before comparing them in pure `require`
clauses. Frozen VM fixtures include the new path dependency. The node SDK
pins the executable package environments before locking dependents so
later deployment of the share Type preserves the compiler's frozen
source closure.

The Developer report SHA-256 is
`69167495ae50960ff3b3dad462c7185b2031e4ceb319e2405d1dd200c16bcb8f`.
The Architect report SHA-256 is
`af02a921de2fd7b94019b2b9f4003f2293406b6e536dbeb9369c73ec790a77ef`.

### Funded deferred inventory rebates

The separate deferred inventory deployment adds a bought-asset rebate
that is posted into a fully funded Cell. Its swap verifies the signed
limits from the liquid wallet credit. The extension vault funds the entire
additional amount in the same transaction. The rebate Lock commits the
exact inventory operation and both parties, and the SDK retains the issued
OutPoint with the encoded terms. A later spend either pays the trader or
returns the asset to the authority with both signatures. Cancellation uses
the authority's capacity for its asset output and refunds the held storage
to the trader.

Both deployments verify the same immediate curve result and apply the same
permission, balance and terminal Lock rules. The exact child returns the
result through the existing pinned IPC adapter. The receipt deployment
publishes the result with its operation commitment in a separate Cell. The
funded rebate is created in both deployments. Creating a persistent
asset-backed obligation is a change in settlement timing. The result
transport is an independent architectural choice.

The CKB-VM fixture executes a buy with 2 liquid units and 2 reserved units,
then a sell with 25 liquid units and 1 reserved unit. It later redeems the
buy rebate and cancels the sell rebate. Each route also checks a zero-return
baseline and rejects an ungranted return, an excessive reservation, a
wrong Lock, premature credit toward the signed output floor, a foreign
operation witness and a cancellation signed by the wrong party. Existing
inventory swap and liquidity VM cases continue to pass.

The pinned-node Developer and Architect runs each committed 18
transactions and returned the same signed bytes within each delivery
route. They rejected two signed cases per route for a double credit
and foreign closing terms. The paired checker reconciles the two live
curve quotes, the separate token reservations and the redeemed and
cancelled OutPoints. It replays 10 frozen Developer bundles and verifies
all seven Architect ELFs with source checking. It also rejects a changed
reported rebate amount and a quote reference at the commitment height.

| Pinned-node operation | Exact-child cycles | Receipt Type cycles | Exact-child signed bytes | Receipt Type signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Buy and reserve 2 | 3,933,992 | 3,907,845 | 4,920 | 5,251 |
| Sell and reserve 1 | 3,974,518 | 3,901,737 | 4,920 | 5,251 |
| Redeem the buy rebate | 1,689,859 | 1,676,683 | 1,019 | 1,019 |
| Cancel the sell rebate | 3,361,226 | 3,350,213 | 1,156 | 1,156 |

Receipt delivery saved cycles on both issuances and added 331 bytes
to each signed issuance. The terminal spends execute the same funded
rebate Lock and native signer groups in both deployments.

The Rust SDK needed a named-field encoder for ordinary fixed Molecule
structs used inside entry witnesses. The added encoder uses the same
metadata-derived layout, field widths and canonical value checks as the
existing Cell data codec. The live inventory reader also admits the exact
new witness shape and checks the deferred reserve independently of the
route's liquid quote. Both deployments use the existing source grammar,
entry ABI and frozen package closure.

The Developer report SHA-256 is
`4b94fa296735042cda80725f399ac4de62141c31d5efa84ddd2e260ffedebf39`.
The Architect report SHA-256 is
`1ed8d770dbc7990717d89a05c3830a48f881800c1560963293239d9c2137fddf`.

[Deferred custody and terms](../../../examples/finance/deferred-rebate/README.md) · [Pinned-node commands](../../../examples/ckb-sdk-builder/README.md#funded-deferred-inventory-rebates)

### Governed inventory return permissions

The opt-in controller pins the governor and maximum permission bitmap in
its deployment. The governor signs genesis and is distinct from the
extension authority. Each update consumes the authenticated book and
sibling custody Cells, changes the active grants, and advances the book
revision. It preserves the physical amounts, asset and custody Scripts,
capacity, curve terms, fee parameters and adjustment caps. The update
is a separate transaction operation with a signed fee input. The existing
swap and liquidity operations consume the new configuration and enforce
its active grants alongside their original signed limits.

The full signed CKB-VM transactions on both delivery routes reject an
extension authority acting as governor, an out-of-ceiling grant, a stale
revision, a changed cap, a principal transfer and an identical-looking
vault from a different predecessor. The earlier fixed inventory swap,
liquidity and deferred rebate suites passed with the same measured costs.

Each pinned-node assurance run committed 22 transactions and rejected 12
signed candidates. Both delivery paths consumed the quoted predecessor on
revocation. The fresh SDK quote and the signed node dry-run both rejected
the revoked rebate. The post-add charge also failed under the revoked
policy. A zero-return swap and a still-granted post-remove rebate then
settled. Restoring the two grants let a rebate swap and charged stock add
settle under the same economic limits. The paired checker reconstructed the
policy and asset postings, reproduced 14 frozen Developer bundles and
verified eight Architect ELFs with source checking. It rejected a reported
mask that differed from the signed update and a pre-revocation quote
reference moved to the commitment height.

| Pinned-node operation | Exact-child cycles | Receipt Type cycles | Exact-child signed bytes | Receipt Type signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Revoke two return permissions | 1,961,786 | 1,968,455 | 4,204 | 4,204 |
| Execute a zero-return swap | 3,856,464 | 3,826,014 | 4,650 | 4,981 |
| Apply the still-granted post-remove rebate | 3,839,965 | 3,780,689 | 4,650 | 4,981 |
| Restore two return permissions | 1,990,482 | 1,987,252 | 4,204 | 4,204 |
| Apply the restored after-swap rebate | 3,880,611 | 3,866,457 | 4,650 | 4,981 |
| Apply the restored post-add charge | 3,839,616 | 3,797,393 | 4,650 | 4,981 |

Both governance variants use the same update logic and signed transaction
shape. The callback transport changes the cost of the four priced operations.
Receipt delivery used fewer cycles in those four cases and added 331 bytes
to each signed priced transaction.

The SDK builds policy-only data from the fixed book and configuration
schemas. It validates the requested bitmap and preserves all named fields
outside the revision and active permissions. The shared controller checks
exact custody lineage and the actual signed update. The existing source
grammar, entry witness ABI and frozen package tooling supported both
result delivery paths.

The Developer and Architect node report SHA-256 values are
`0549a072f3c9202754704baf49f8d6e5b513dfae0c6bc37cc36f1e9cfcbf2481`
and `62a1b5ec30b35ab55b6cc1d01371da65af852105ecf5eef34c3826a8d37f5c9e`.

[Governor and witness contract](../../../examples/finance/inventory-settlement/README.md#governed-return-permissions) · [Pinned-node comparison commands](../../../examples/ckb-sdk-builder/README.md#governed-inventory-permissions)

### Same-manager hook across two pools

The check-only extension covers the multi-pool reference application in
[#78](https://github.com/CellScript-Labs/CellScript/issues/78). The independent
package uses the public layout and route descriptor. A separate controller
reuses the public route verifier and pins one manager, the genesis HeaderDep
and the exact callback executable. The two pool Types each retain their own
state and custody lineage. The approval commits the ordered pair of full
pool identities, each actual predecessor and both state data hashes for each
leg. Each pool has its own reserve-growth cap. The hook can approve or deny
the route. Asset movement, pricing and recovery follow the existing route
and pool rules.

Each of the four pinned-node runs committed 18 transactions and rejected
five signed candidates. Both transports settled 1,000 X through 4,935 Y for
14,377 Z in exact-input mode, then 890 X through 4,309 Y for 12,000 Z in
exact-output mode. Both rejected redirected Z delivery, a missing genesis
HeaderDep and a priced 1,600 X trade exceeding the hook limits. The child
controller rejected the substituted CellDep, and the receipt variant
rejected the altered approval. The trader recovered the entire funded
balance of 3,110 X and the remaining capacity with the original
authorization after the denied trade.

| Pinned-node operation | Exact-child cycles | Receipt Type cycles | Exact-child signed bytes | Receipt Type signed bytes |
| --- | ---: | ---: | ---: | ---: |
| Exact-input route | 7,948,877 | 7,934,411 | 5,205 | 5,455 |
| Exact-output route | 7,884,105 | 7,928,707 | 5,205 | 5,455 |
| Recover the rejected intent | 1,851,797 | 1,862,469 | 1,171 | 1,171 |

The receipt added 250 serialized bytes per approved trade and kept
occupied capacity in a manager-owned output. The exact child delivered the
same approval through a 32-byte pipe result. The cycle ordering varied
by amount mode. The paired checker decoded the signed transactions,
reconciled both reserve cohorts and client asset postings against independent
floor and ceiling price calculations, and checked that receipt capacity came
from the manager. In each transport the tool replayed seven frozen Developer
bundles and verified eight Architect ELFs with source checking.

The integration needed a public callable for the existing route verifier.
The current grammar, fixed nested records, witness ABI, compiler,
standalone artifact checker and frozen package tools supported both delivery
paths. These are first-party integration runs using ordinary public packages.
An outside developer's reproduction and independent human security review
remain open for the broader extension corpus.

| Route | Assurance | Node report SHA-256 |
| --- | --- | --- |
| Exact child | Developer | `407fe7d4125545e113c4ba74970ee06d5b8073a65c7ceb03db06cca73efaeb02` |
| Exact child | Architect | `b82f9be6b7b81c9fe977ba456f4e1e2f9d0c5517f4d13981344ed80062d4a46f` |
| Receipt Type | Developer | `a52467b3b799458366dcb215584c7940981ff516962fe4736610b5d82f8aa43e` |
| Receipt Type | Architect | `89308bfe8a21973e34c97fb8920e1df4146eaaf644ec123da347fedc1e43b48f` |

[Hook contract](../../../examples/finance/route-hook/README.md) · [Pinned-node reproduction](../../../examples/ckb-sdk-builder/README.md#one-manager-across-two-pools)

### Stateful differential solvency

The [independent model](../../../crates/cellscript-tools/src/finance_assurance/solvency/accounts.rs)
reads packed Cell data and live outputs. It has no dependency on the code
used by the SDK to quote or build a settlement. The replay consumes the
observed untyped miner funding at bootstrap and authenticates every later
resolved input against a prior signed output by exact OutPoint and bytes.
It checks signed and raw transaction hashes, prevents spending a predecessor
twice, and applies only reported node commitments. Rejected dry-runs check
the same live predecessors without advancing the ledger.

| Profile | Independently reconciled accounts |
| --- | --- |
| Mixed concentrated extension with a wallet and a Claim | Exact asset issuance, wallet balances, each Claim class and its vault, range Positions and the independently backed extension. The six concentrated reserve categories are principal, Position fees, protocol fees, extension fees, Claim backing and idle surplus. |
| Ordered multi-pool Position settlement | Both distinct pool reserve cohorts and their positions, all wallet asset accounts and separate Claim vaults before and after the ordered settlement. The model derives active liquidity from the exact live Position ranges and compares crystallized Position fees with the owning pool's allocation. |
| Typed and native backed Claims | Each issued ticket class, its own typed reserve or native shannons, the constant-product reserves and LP supply, and capacity by full Lock hash. Occupied storage, native Claim backing and other unoccupied capacity sum to the physical Cell capacity. |

| Paired node campaign | Commitments per run | Rejected candidates per run |
| --- | ---: | ---: |
| Mixed extension, exact child | 20 | 6 |
| Mixed extension, Type receipt | 20 | 6 |
| Multi-pool Position settlement, partitioned replay | 18 | 6 |
| Multi-pool Position settlement, complete replay | 18 | 6 |
| Typed and native backed Claims | 27 | 0 |

The exact-child and Type receipt campaigns agreed at all 20 economic
checkpoints. The partitioned and complete Position replay campaigns agreed
at all 18. The comparison paired pools by their ordered full asset Types
and Positions by their pool, owner and range. Wallet assets, reserves,
Position balances, Claim liabilities and extension balances matched.
Transaction sizes and execution costs remained specific to each deployment.
The native Claim campaign tracked 600 CKB of backing at issuance and zero
after final redemption, with the vault's occupied storage still funded.

| Signed operation | Architecture | Node cycles | Signed bytes |
| --- | --- | ---: | ---: |
| Wallet-first mixed extension | Exact child | 8,867,947 | 10,857 |
| Wallet-first mixed extension | Type receipt | 8,726,638 | 10,820 |
| Claim-first mixed extension | Exact child | 8,269,454 | 9,791 |
| Claim-first mixed extension | Type receipt | 8,172,189 | 9,754 |
| Ordered multi-pool Position settlement | Partitioned replay | 17,059,012 | 18,121 |
| Ordered multi-pool Position settlement | Complete replay | 19,755,629 | 18,121 |

The financial units and CKB capacity are counted once. A typed Claim vault's
tickets must equal its supply and its own sibling reserve. A native vault's
supply must equal its capacity after storage. Reserve lineage binds each
Cell to its immediate parent, full asset Type and controller. Claim backing
outside a pool and separate extension custody never enter that pool's
principal or fee columns. Wallet amounts and capacity are reported
by full Script hash.

The JSON report binds both node archives, compiler, chain, application,
model source and signed deployment coordinates. It records exact committed
transaction and witness sizes, fees and node cycle observations. Frozen
Developer bundle replay and standalone Architect ELF verification remain
part of the check. The five pairs replayed 70 frozen Developer bundles and
verified 42 Architect ELFs with source checking.

| Campaign | Solvency report SHA-256 |
| --- | --- |
| Mixed extension, exact child | `430395a0a2221429859ce17367c947b7b90db13bed67116a9c526cd8da03e6f0` |
| Mixed extension, Type receipt | `aa8fd336678e253db85c7248ca4022fab6fd3619b1b67d93e665ca06b6db04af` |
| Multi-pool Position settlement, partitioned replay | `d9ebab1c6fd332d93d9fd1a9f5e8d58cd03274e9541b6db3cbaf1cb6b88c401f` |
| Multi-pool Position settlement, complete replay | `1b84f9c96adcc34b8420033bf565f890ad70634d1081b4aa32451f3b0aa9421f` |
| Typed and native backed Claims | `267ba55d458741d75e68ec4577117f570cdaf3aaa2d5fdb617f68624a4491312` |

The backed-Claims fixture compiles two programs that it does not deploy.
The history checker verifies the exact ELF inventory committed by bootstrap
and checks the assurance sidecars in the full build directory. All deployed
code Cells must match the declared set and pass the same source and artifact
checks. Full-build qualification still requires the complete ELF inventory.
Removing a deployed code hash from both reports failed deployment coverage.
The ledger rejected an archived input amount changed in both assurance
reports because it disagreed with the signed predecessor. A focused test
also rejected shifting liability between two native vaults with unchanged
aggregate backing.

This model covers the listed finite histories and the current fixed record
layouts. Complete tick-index reconstruction, pricing and operation-order
checks are covered by the existing profile-specific comparisons.
[Native Claim histories](#generated-native-claim-campaign) exercise generated
sequences and shrinking. [Concentrated liquidity histories](#generated-concentrated-liquidity-campaign)
exercise mixed funding, tick crossings and fee collection.
[Script replay](#script-costs-through-first-rejection) records late rejection
ceilings for three paired architecture comparisons. This tooling uses the
existing compiler, grammar, ABI and package formats.

[Run the paired campaigns](../../../examples/ckb-sdk-builder/README.md#replay-financial-solvency-across-a-signed-history)

### Protocol fee custody and Claim solvency

The concentrated custody comparison now replays both signed histories from
bootstrap funding through final payout. It resolves each input against the
previous signed output and reconciles issued assets and occupied CKB after
each commitment. The independent vault is linked to its exact pool and
current fee policy. Its balance must equal the amount in each of its two
reserve siblings. The pool's protocol-fee columns are zero for this design,
so a liability can enter the balance sheet only once.

The comparison matches both designs at the same signed operations. It compares
the pool's accounting columns by asset, Position balances by owner and range,
wallet balances by full Lock, and Claim vault balances and ticket holdings by
asset. Each report also retains the custody identities, signed transaction hashes
and physical capacity costs. The matched accounting
lets the two custody layouts keep their own genesis costs and live Cell
footprints.

The paired checks retain the existing governance, trade, collection and
redemption assertions, frozen-source replay and standalone ELF verification.
The Claim profile requires 20 named operations and six named rejections.
Coverage checks their exact dispositions independently of how many
transactions deploy code and fund the wallets. The original Claim archives
also pass the new replay. Their solvency report SHA-256 is
`be81683984d21bd67127afdc371b4307f6ac9918da4e00c04873a776a0c583d0`.

The rebuilt fixtures accrued two units of asset A and four of asset B.
They moved the same fees into Claim backing across three collections and
settled all five redemptions with zero remaining Claim supply. Each of the
four pinned-node runs committed 23 transactions, including three deployment
and wallet funding transactions, and rejected six signed candidates on
CKB revision `f7fa4436737756f97a24e254f22c13a36316ecea`. Within each
custody design, the assurance modes produced identical signed transaction
hashes, capacity movements and cycle counts. The checker reconciled 20
checkpoints, replayed 36 frozen-source bundles and independently verified
17 deployed ELFs. The fresh solvency report SHA-256 is
`3bf2c9bf7505015c73c0ac8286a6fc92bee6091a24b25bb9237a9111cf76d027`.

Independent custody adds a vault and its two reserves to fee accrual.
Collection can then spend those Cells while leaving the live pool and
its reserves available.

| Signed operation | In-pool cycles | Independent cycles | In-pool bytes | Independent bytes |
| --- | ---: | ---: | ---: | ---: |
| Initial fee accrual | 3,027,587 | 3,368,785 | 5,382 | 6,861 |
| Two-asset Claim collection | 3,054,103 | 2,812,050 | 4,794 | 4,345 |

#### ELF size regression found by the custody replay

Both in-pool builds initially produced a 131,144-byte ELF and failed the
existing 131,072-byte ceiling. The compiler emitted field names and numeric
type descriptors into read-only data even though generated code had no
references to them. Code generation now omits those descriptors for all
programs. Field layouts remain available through the typed metadata and
artifact sidecars.

A controlled rebuild of the same frozen in-pool sources produced a
130,720-byte ELF with identical public interface and typed-semantics
hashes. It removed 424 bytes of read-only data and relocated 48 references
to the same 12 constants. Both versions contained 32,502 instructions.
A `--frozen` build reproduced the compact artifact with the same package
lock hash. The existing grammar, witness ABI and frozen package format
support this change. Cache generation v357 invalidates affected artifacts.

[Run the concentrated treasury and Claim comparisons](../../../examples/ckb-sdk-builder/README.md#concentrated-protocol-fee-claims)

### Script costs through first rejection

The pinned Node's dry-run returns aggregate cycles on success and a Script
failure on rejection. This replay resolves the exact archived signed
transactions with the ordinary CKB resolver, the exported Cells and headers
and the archived chain specification. Block headers, parent links, transaction
and witness commitments, and the observed input Cells are checked before
measuring. Each recorded commitment is also checked against the entire
signed transaction in the canonical export.
[Pinned CKB estimator](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/rpc/src/module/chain.rs#L2343)

CKB's detailed Script scheduler exposes the consumed cycles of a nonzero
exit, including its child execution. The replay sums the preceding groups
and the first rejecting group in verifier order. At that exact limit, the
ordinary verifier reaches the same recorded failure. A limit one cycle lower
yields cycle exhaustion. Each workload is replayed at both ends of the
archived tip interval, which runs from the previous reported commitment to
the block before the next one. Both ends produced the same verdict and
cycle count. The accepted controls also matched the node's exact aggregate
cycles.
[Pinned CKB Script scheduler](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/script/src/verify.rs#L542)

The Developer and Architect reports agreed for 12 accepted controls and
34 rejected candidates. The limits apply the same cycle, serialized
transaction and witness ceilings to both architectures in each family.
The highest measured cost through rejection in each lane was as follows.

| Lane | Most expensive rejection | Cycles through rejection | Cycle ceiling |
| --- | --- | ---: | ---: |
| Two-pool hook, exact child | Excess reserve growth | 3,912,517 | 12,000,000 |
| Two-pool hook, Type receipt | Excess reserve growth | 5,771,108 | 12,000,000 |
| Mixed extension, exact child | Second rate | 8,061,816 | 12,000,000 |
| Mixed extension, Type receipt | Second rate | 7,175,195 | 12,000,000 |
| Multi-pool Position, partitioned replay | Peer curve | 16,106,691 | 28,000,000 |
| Multi-pool Position, complete replay | Peer curve | 13,699,876 | 28,000,000 |

With the same two-pool policy, the child controller rejected excess growth
in its Lock group. The Type receipt reached the equivalent check later in
verifier order. In the Position batch, complete replay cost 2,696,617 more
cycles for the valid transaction and reached the peer-curve rejection
2,406,815 cycles sooner. These measurements cover Script execution for the
signed workloads in the [frozen inventory](../../../tests/fixtures/finance_node_script_limits.json).
Node contention, host latency and other rejection paths have their own
evidence requirements.

Changing an exported witness failed the block commitment check. Omitting
the excess-growth case failed the frozen inventory check. The generated
Script cost report has SHA-256
`873c33ce460e2d5db829b814d6f1e82129605058a32c471922b59acb8a1966ff`.
The replay uses the locked CKB scheduler and a test-only CKB resource
dependency to load the archived chain specification. The existing
compiler, grammar, ABI and package formats support these measurements.

[Export and replay commands](../../../examples/ckb-sdk-builder/README.md#measure-archived-script-rejection-costs)

### Generated native Claim campaign

Two seeded campaigns each execute 28 ordered commands against authenticated
native CKB and typed token reserves in a constant-product pool. Both owners
hold independently backed native and token Claims. Each round interleaves
four Claim-funded swaps, one donation and an LP deposit and withdrawal.
Both swap directions and both amount modes execute with ordinary signed
transactions. The fixture selects the existing pool lifecycle entry to
admit donations and pins the Claim program to that exact executable.
Each owner redeems both remaining Claims in one signed closing transaction.

The [campaign generator](../../../examples/finance_client/native_claim_campaign.rs)
uses a fixed SplitMix64 stream. The SDK quotes the selected commands and
the independent [BigInt model](../../../tests/support/finance_model.mjs)
checks every reserve transition, payment, fee rounding and share change.
The [execution harness](../../../tests/support/finance_native_campaign.rs)
then signs each candidate and runs every required Script group in CKB-VM.
It measures the actual pool principal, every holder's wallet and Claim
backing, and live LP supply. It also checks the sum of assets across the
pool, holder wallets and vaults. Storage capacity is accounted for
separately from spendable principal. Closing checks return each Claim's
capacity to the holder and leave zero principal in its vault.

Both seeds conserved 3,262 CKB of tracked principal and 20,000,000 token
units throughout the generated trades. Each archive contains 53 accepted
transactions and one rejected setup candidate. Both owners finished with
zero Claim supply and no LP shares from the generated deposits. The
highest accepted cost was 3,387,353 cycles under the 7,000,000-cycle
campaign ceiling. A separate archive replay reproduced all 108 transaction
verdicts in fresh VM contexts.

| Seed | VM transaction archive ID |
| --- | --- |
| `0x2027` | `6f6e0c1a859da2c2cdaadda03bd5ae1d5b9450c4cba520631f45169cab43d336` |
| `0x434b42` | `c028a861c2e323cb5b901672820e220cbcb47e9de8db6bb77818f400cb59ab1d` |

The reducer removes contiguous blocks of commands and reruns each admissible
candidate from the same signed opening state. It preserves the failing
command and invariant. Smaller candidates regenerate their quotes, Cells
and signatures. The original and reduced prefixes retain each signed
candidate and its input Cells when the failure reaches transaction
construction. In ten replay attempts, an injected one-shannon observation
fault reduced from 28 commands to the deposit and withdrawal required to
reproduce the mismatch. CKB-VM accepts both signed withdrawals in that
exercise.

```bash
cargo test --locked -p cellscript --test finance_protocol \
  generated_native_claim_campaign_replays_and_shrinks_signed_histories
```

The archives are written under `target/finance-native-campaigns`. A real
failure retains a `reduced-plan.json` beside the original and reduced
archives. Set `CELLSCRIPT_FINANCE_NATIVE_PLAN` to that plan and rerun the
same test. Replays write to a path keyed by the plan hash. To restore the
archived transaction bytes in a fresh VM context, run the archive replay.

```bash
CELLSCRIPT_FINANCE_ARCHIVE=target/finance-native-campaigns/0000000000002027 \
  cargo test --locked -p cellscript --test finance_archive_replay \
  archived_financial_transactions_replay_from_bound_bytes_in_fresh_contexts -- --ignored
```

#### Pinned-node replay

The disposable node runs the same two plans with the same BigInt oracle and
the same lifecycle Lock entry. Developer mode compiles the frozen source.
Architect mode independently verifies its artifacts and complete transaction
bundles. Both use real owner signatures and wait for the node to commit the
transactions before measuring the resulting Cells.

The archive checker reconstructs balances from signed transaction bytes in
block order. It binds each reserve to its own controller and parent state.
For an untyped native reserve it checks that physical capacity minus
occupied capacity equals declared principal. It accounts for Claim backing,
pool principal, storage and fees separately. Each wallet posting is traced
through its signed OutPoints, and the pool witness binds the command,
amount limits and owner. Both closing transactions must consume the
holder's own tickets, pay their exact value and return their full capacity.

The pinned CKB binary was built from
`f7fa4436737756f97a24e254f22c13a36316ecea` with ckb-sdk-rust v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Each run committed 54
transactions, including the 28 generated commands and two atomic closings.
For each seed, Developer and Architect committed the same signed transaction
bytes and measured the same Script costs. All four runs matched the VM
histories at every checkpoint, including both owners' wallet deltas,
Claim balances and LP shares, pool reserves, and the payouts and storage
refunds at closing. Each run reconciled 3,262 CKB of tracked principal and
20,000,000 token units. The largest generated transaction was 3,316 bytes
with a 401-byte witness total.

| Seed | Peak generated cycles in either mode | Ordered signed transaction digest |
| --- | ---: | --- |
| `0x2027` | 3,387,326 | `facc28e81751d8e5eea8cb76a9e9971e94d305251030bddd4bb310160f3284c8` |
| `0x434b42` | 3,382,997 | `7b5d1bb6e15b3bc4bd9202fc464dce38dddef69f2666ce5383a63b885801c341` |

The digest is CKB BLAKE2b-256 over the ordered 32-byte signed transaction
hashes, including setup and closing transactions. Each paired archive
reconstructed all 54 committed balance sheets, replayed 37 frozen Developer
bundles and independently verified all seven deployed Architect ELFs. The
closed vaults held zero native Claim backing in both final balance sheets.

The checker previously assumed that every pool reserve had an asset Type.
The new capacity check removes that limitation using the existing reserve
Lock and custody data. The campaign uses the existing lifecycle entry,
witness ABI, grammar and package interfaces. Developer and Architect are
two assurance modes for this same protocol architecture.

[Run the paired node replay](../../../examples/ckb-sdk-builder/README.md#replay-a-generated-native-claim-campaign)

### Generated concentrated liquidity campaign

Each seed opens four overlapping and disjoint ranges under two owners.
Six rounds interleave mixed range settlements and fee donations. Every
mixed settlement trades in the same transaction as a Position deposit.
Half withdraw part of their Position first. The plans cover both trade
directions and amount modes, and every swap crosses at least one initialized
tick. Each owner collects the proceeds from their two Positions.

The [BigInt ledger](../../../tests/support/finance_concentrated_campaign.mjs)
derives active liquidity and growth entitlement directly from ranges over
the complete ordered tick set. It independently calculates wallet postings,
principal, fees and carried rounding fractions. The
[signed execution harness](../../../tests/support/finance_concentrated_campaign.rs)
checks both owners' live Cells at each revision. It compares the tick order
from the signed proof with the model and reconstructs the final tick index
through the signed pool history. The oracle shares its integer primitives
with the existing math specification. Extracting them preserved all 8,516
reference vectors byte for byte.

Split receipts use two Type groups for mixed settlement. The unified receipt
runs the same two checks in one Type group. Both deployments receive the
same generated economic terms, custody and owner requirements, and resource
ceilings of 10,000,000 cycles, 12,288 transaction bytes and 8,192 witness bytes.
The comparison uses wallet balances, reserves, positions, and tick contents.
The tree roots commit to each deployment's actual pool identity. Both
deployments use the existing compiler, witness ABI and package resolution.

Each seed produced 42 accepted signed transactions per architecture,
including 34 generated operations. The 24 swaps in each history crossed
37 initialized boundaries. Both deployments agreed at all checkpoints and
conserved 100,000 units of each issued asset. All four Positions collected
their own whole-unit fees. The remaining fee inventory was [1, 3] units
for the first seed and [2, 2] for the second.

| Seed | Split peak swap cycles | Unified peak swap cycles | Split total swap cycles | Unified total swap cycles |
| --- | ---: | ---: | ---: | ---: |
| `0x2027` | 5,060,885 | 4,967,662 | 107,863,403 | 105,870,529 |
| `0x434b42` | 5,050,127 | 4,946,114 | 107,875,194 | 105,797,322 |

For both seeds the largest mixed settlement was 10,117 bytes with split
receipts and 9,730 bytes with the unified receipt. Peak witness totals
were 6,455 and 6,411 bytes respectively. The unified deployment saves a
receipt output and Type execution while still checking the curve and the
funding transcript under the same signed terms.

```bash
cargo test --locked -p cellscript --test finance_concentrated_pool \
  generated_mixed_range_campaign_agrees_under_split_and_unified_receipts
```

The generated plan, per-command balance sheets and signed transaction archives
are under `target/finance-concentrated-campaign/<seed>/<architecture>`.

| Seed | Receipt architecture | VM transaction archive ID |
| --- | --- | --- |
| `0x2027` | Split | `691db49f3fbfbdfa60f32285a354d7d57f7908af76ec2458efcdcc4b619c99b0` |
| `0x2027` | Unified | `5d9b8bdb5c980834427a51fb5d90398d805d6b7ebb39a7a340730936c373b432` |
| `0x434b42` | Split | `2e69465a6d141b97567ee930e403067a5a624843f54fe17ef689255eb400967d` |
| `0x434b42` | Unified | `2f5d56ea981e5456fdf912657b0679f73d9b06e0ffc84c04af9702646b15e2e0` |

Fresh VM contexts reproduced all 168 transaction verdicts and cycle
counts from the archived signed bytes.

```bash
CELLSCRIPT_FINANCE_ARCHIVE=target/finance-concentrated-campaign/0000000000002027/split \
  cargo test --locked -p cellscript --test finance_archive_replay \
  archived_financial_transactions_replay_from_bound_bytes_in_fresh_contexts -- --ignored
```

#### Pinned-node concentrated liquidity replay

The disposable CKB node runs both seeds under Developer and Architect
assurance for each receipt architecture. Its harness and the CKB-VM test
share the generator and the same BigInt source files. For each history the
node fixture observes the live successor Cells and reconstructs the final
tick index from committed blocks.

The archive checker rebuilds the live Cell set from the signed transactions
in block order. It binds each posting to its own pool predecessor and
Position Type, reconciles wallet assets, independently rebuilds the sparse
tick root, and checks each Position's accrued fees. For mixed settlements it
decodes the signed order terms, funding, wallet movements and tick steps.
The comparison then matches the two qualified node histories to the VM
history and compares resource use with the same ceilings.

CKB was pinned to `f7fa4436737756f97a24e254f22c13a36316ecea` and
ckb-sdk-rust v5.1.0 to `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
Each run committed 44 transactions, including 34 generated commands.
Developer and Architect committed identical signed bytes for each
seed and architecture. Both owners' balances, collected fees and tick
histories matched the signed VM campaigns. Altering a reported tick's
growth in both assurance reports failed the signed root check. Altering
a generated order amount in both reports failed the signed terms check.

| Seed | Receipt architecture | Ordered signed transaction digest |
| --- | --- | --- |
| `0x2027` | Split | `64ac9d256bfcaf7918f4ddaca4c1550f371ba9acbae3450408efb0ddc01e31dc` |
| `0x2027` | Unified | `38957cd4eb49b67be16066dfb1e76ecec8864041251501f2d1c5dc4dc74cc0b6` |
| `0x434b42` | Split | `65ce72d701c5b6f5aba313b439f76a5b16a26e0314aeb50b232f027ec6aa2d1a` |
| `0x434b42` | Unified | `c08625e42445dc52067901eedb4a416bdb26438a5574b38ee73f82e8f5aee8fd` |

The digest hashes the ordered CKB BLAKE2b-256 hashes of the complete
signed transactions, including setup. Each assurance pair rebuilt all
44 balance sheets and replayed 39 frozen Developer bundles. The
independent verifier qualified seven deployed ELFs for each split seed
and six for each unified seed. The comparison command matched both
qualified architectures to the archived VM history for each seed. After
sharing the generator with the node example, the VM rerun reproduced all
four campaign reports byte for byte.

| Seed | Split peak swap cycles | Unified peak swap cycles | Split total swap cycles | Unified total swap cycles |
| --- | ---: | ---: | ---: | ---: |
| `0x2027` | 5,030,119 | 4,956,857 | 107,785,562 | 105,796,849 |
| `0x434b42` | 5,037,394 | 4,945,833 | 107,722,466 | 105,664,365 |

The unified receipt reduced total swap cycles by 1.88% across the two
seeds. The largest split settlement was 10,154 bytes. The largest unified
settlement was 9,767 bytes. Their peak witness totals were 6,455 and
6,411 bytes. The node evidence uses the same protocol packages and witness
ABI as the VM cases. The archive decoder uses the existing canonical tick
step width to read the mixed-settlement proof.

Within each architecture, the frozen source contexts were byte-identical
across seeds. Multiple seed histories can share frozen-source compilation
in a single replay batch while checking each signed bundle independently.

[Replay the paired node histories](../../../examples/ckb-sdk-builder/README.md#replay-a-generated-concentrated-range-campaign)

### Generated mixed extension campaign

Each seed opens two adjacent Positions and funds a separately backed Claim
for each of two enforced fungible assets. Eight atomic settlements exercise
both funding orders, both trade directions and amount modes, and extension
charges and funded rebates. Every order crosses tick 4156.
The governor changes the two fee rates twice. The run then withdraws the
extension inventory, pays the treasury liability, and redeems both Claim
tickets with their original storage capacity refunds. Position fee
entitlements remain backed in the pool.

The [BigInt ledger](../../../tests/support/finance_extension_campaign.mjs)
tracks trader, Claim holder, extension authority and treasury balances.
It independently computes the swap amounts and fee postings, checks the
extension reserve after each leg, and attributes growth to the Positions
that were active. The node harness compares these results with confirmed
Cells and the tick index replayed from committed blocks.

The archive checker rebuilds custody and capacity from the signed
transactions. It binds each order to its signed terms and live policy,
checks wallet and Claim funding and extension reserve movements in order,
and rebuilds the tick root and Position accrual from the signed pools.
It qualifies the exact child and receipt Type deliveries against the same
economic history and the same ceilings of 12,000,000 cycles, 12,288
transaction bytes, and 8,192 witness bytes per pair.

The pinned CKB node used `f7fa4436737756f97a24e254f22c13a36316ecea`
with ckb-sdk-rust v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
Each history committed 29 signed transactions, including eight pairs and
16 tick crossings. Both deliveries agreed at every checkpoint and
conserved 1,000,000 units of each issued asset. The remaining Position
entitlements were [8, 7] and [7, 7] units, with [17, 16] units retained
in the pool's LP fee inventory.

Developer and Architect committed identical signed transactions for each
seed and delivery. Each archive replay reconstructed 29 balance sheets
and replayed 25 frozen Developer bundles. The independent verifier checked
ten deployed ELFs for exact child delivery and nine for receipt Type
delivery. Both architectures rejected the two unauthorized policy update
attempts and an excess treasury collection. The archive checker also
rejected changes to both copies of the intermediate extension balance and
the initialized tick growth.

| Seed | Extension delivery | Ordered signed transaction digest |
| --- | --- | --- |
| `8231` | Exact child | `e82d401c44b5d6517c345e20231655b8611ab624aa50daa9cea24d0e99cc7e96` |
| `8231` | Receipt Type | `1bfc7512ee0f87b75fbb7919af98c566b084084eac9af4ee76f3187277d4e221` |
| `4410178` | Exact child | `21d959e767c1985624260ab568fe190f2c794d8e23655560f8d24a1ddfaef04e` |
| `4410178` | Receipt Type | `e214e8eb35ac2a2f91fad66129c7dad5708f51c828b34e8e45683767659ae84e` |

The digest hashes the ordered CKB BLAKE2b-256 hashes of the complete
signed transactions, including setup.

| Seed | Exact child peak cycles | Receipt Type peak cycles | Exact child total cycles | Receipt Type total cycles |
| --- | ---: | ---: | ---: | ---: |
| `8231` | 8,880,828 | 8,768,076 | 70,756,957 | 69,859,392 |
| `4410178` | 8,865,565 | 8,763,480 | 70,763,191 | 69,918,751 |

The receipt Type used 1.23% fewer cycles across the 16 pairs and removed
one 37-byte code dependency from each pair. Peak transaction sizes were
10,958 bytes for the exact child and 10,921 bytes for the receipt Type.
Both reached a 5,159-byte peak witness total. This saving comes from the
delivery architecture. Both paths use the existing compiler, grammar,
witness ABI and package resolver. The tooling change extends independent
replay from a fixed two-pair case to a generated history, including
authenticated policy updates and full Claim redemption.

[Replay the paired node histories](../../../examples/ckb-sdk-builder/README.md#replay-a-generated-mixed-extension-campaign)

### Generated two-hop route campaign

Each seed opens two constant-product pools and two concentrated pools over
three independently issued assets. Two wallet signers execute eight
two-hop splits, covering both directions, six exact-output orders and two
exact-input orders. Each of the two branches uses its own pools and its
own funded concentrated input. The first signer commits a competing swap
while the other holds an unsigned quote. That quote becomes stale and the
second holder builds again from the confirmed successors with the same
exact-output terms.

The [independent model](../../../tests/support/finance_mixed_route_campaign.mjs)
enumerates both disjoint path assignments and every whole-unit split of the
requested amount. It calculates constant-product results with integer
division and computes concentrated price changes on the integer price grid.
Each run checks the selected allocation's optimum and reconciles both
wallets, all pool principal and fee balances and total issuance. The
campaign uses one funded range per concentrated pool and keeps the prices
inside those ranges. The preceding concentrated range and mixed extension
campaigns exercise initialized tick crossings.

The archive checker reconstructs the live Cell set, checks signed receipt
and wallet funding coordinates, derives per-leg amounts from actual reserve
changes and reruns the same independent oracle against the signed history.
Each pair is held to 22,000,000 cycles, 24,576 transaction bytes and 8,192
witness bytes.

The pinned CKB revision was `f7fa4436737756f97a24e254f22c13a36316ecea`.
The Rust SDK was v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
Each history committed 25 transactions, including eight routes. The searches
examined 286 split allocations for seed `8231` and 290 for `4410178`.
Both deployments settled the same allocations and balances up to a single
consistent relabeling of the two pools in each family. Each signer kept
their own opening middle-asset balance. All three enforced assets retained
their original 1,000,000-unit supplies.

Developer and Architect runs committed identical signed transactions for
each seed and deployment. Each of the four paired replays rebuilt 25
balance sheets and replayed 17 frozen Developer bundles. Independent
verification passed on 12 deployed ELFs for the split build and 11 for
the unified build. The archive checker rejects a substituted funding
OutPoint and a stale quote record that names a different spent predecessor,
even when both assurance reports contain the same edit.

| Seed | Split peak cycles | Unified peak cycles | Split total cycles | Unified total cycles |
| --- | ---: | ---: | ---: | ---: |
| `8231` | 7,158,681 | 7,195,057 | 56,767,080 | 57,044,353 |
| `4410178` | 7,172,094 | 7,217,677 | 56,868,907 | 57,115,565 |

Every matched route had identical transaction and witness sizes across
deployments. The peaks were 12,663 transaction bytes and 3,237 witness
bytes. Both use the ordinary swap receipt for every route leg. The split
deployment uses its separate funding receipt during Position setup.
Under the same route terms the unified deployment used 0.46% more cycles
across the 16 matched routes. Both deployments use the existing compiler,
grammar, ABI and package resolver.

| Seed | Receipt deployment | Ordered signed transaction digest |
| --- | --- | --- |
| `8231` | Split | `cd8e7c212e8135b7d8032e206011d10e456bba864d497ec56d4529d81077c980` |
| `8231` | Unified | `e22bb662f0eddb2ccf02f71a088cbcca43b1ad6c89979549c93afeb1a0aba74d` |
| `4410178` | Split | `82f5f9d31e4d225cbb0249e7dd967f4c9d8d2aaef7385ced19182f8a98c50b5a` |
| `4410178` | Unified | `ddd97bb25b83f81e1e1d727fb91d6f6ae1dccc500432727a933fa3ba4458827f` |

The digest hashes the ordered CKB BLAKE2b-256 hashes of every signed
commitment, including setup.

[Replay the paired node histories](../../../examples/ckb-sdk-builder/README.md#replay-a-generated-two-hop-route-campaign)

### Generated Position migration campaign

Two issued assets fund an export Position and an import Position in
separate deployments. A generated plan executes two source donations,
two destination transactions with ordered swaps and donations, three
partial migrations and a full source exit. The four migrations exercise
exact input, explicit skip and exact output. The owner collects whole-unit
fees from both Positions. The source finishes with zero shares, no
initialized ticks and its fractional fee carry still attached to its
original Type.

The competing trader has a separate Lock and token balance. The trader's
first ordered pair consumes the quoted destination predecessor. The
owner abandons the unsigned candidate and rebuilds with the same command
and published permit. The source predecessor and both Position identities
carry through the rebuild. Each migration uses its source withdrawal to
fund the optional rebalance and target deposit.

The [independent ledger](../../../tests/support/finance_position_migration_campaign.mjs)
computes the two swap prefixes, withdrawal and deposit rounding, reserve
principal, fee growth, whole fees and fractional carry. It reconciles both
wallets and all reserve accounts at every checkpoint. The archive
checker reconstructs the balance sheets and tick roots from signed Cells,
binds the permit and order witnesses and checks each owner's payment.
The two deployments use the same published terms and resource ceilings.
Rebalanced migrations have a limit of 12,000,000 cycles, 16,384 transaction
bytes and 8,192 witness bytes. Funding-only operations use 6,000,000 cycles,
12,288 transaction bytes and 4,096 witness bytes.

CKB was pinned to `f7fa4436737756f97a24e254f22c13a36316ecea` and
ckb-sdk-rust v5.1.0 to `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
Each history committed 22 transactions, including 10 generated operations.
Both receipt deployments matched the independent ledger for each seed.
The owner collected [64, 43] source fees for seed `8231` and [72, 36] for
seed `4410178`, and [5, 6] destination fees for both. Each pool held [1, 1]
whole units of fee rounding residue after collection. The source also
held [3, 3] or [2, 2] units of principal rounding residue, respectively.

| Seed | Split peak rebalance cycles | Unified peak rebalance cycles | Split total rebalance cycles | Unified total rebalance cycles |
| --- | ---: | ---: | ---: | ---: |
| `8231` | 5,031,922 | 4,911,406 | 14,938,773 | 14,588,998 |
| `4410178` | 5,026,375 | 4,911,229 | 14,933,303 | 14,536,560 |

Across the six rebalanced migrations, the unified receipt used 2.50%
fewer cycles. Each transaction went from 10,810 to 10,423 bytes, and
its witnesses went from 5,063 to 5,019 bytes. One Type group validates
both destination checks in the unified deployment. Both skip migrations
use 3,469 witness bytes. Their transaction sizes differ by 37 bytes
because the unified deployment has one fewer code dependency.
Both paths use the existing compiler, grammar, ABI and package resolver.

These deployments use a single transaction-absolute entry. An ordinary fee
collection in the migration deployment carries a 352-byte zero-filled
order with its four-byte length prefix.

| Seed | Receipt deployment | Ordered signed transaction digest |
| --- | --- | --- |
| `8231` | Split | `05296134bb427ab621354411f5cc2e13be03523e61913fd7b1049d256c350a9e` |
| `8231` | Unified | `5257273e7eb8c97a708677fbbf0e5defe94e3b803110a396835fcd8677af8616` |
| `4410178` | Split | `f9b584552556b7cc54d9b2adfdf517f71f99742094b1f33b4e47df539c0ef1d7` |
| `4410178` | Unified | `d2fc51ae49242fae296199eaf01654b15d516a872271868da857fc725b152b9a` |

The digest hashes the ordered CKB BLAKE2b-256 hashes of all signed
commitments, including setup.

Developer and Architect committed identical signed transactions per seed
and deployment. Each paired replay rebuilt all 22 balance sheets and
reproduced 15 frozen Developer bundles. Standalone verification qualified
ten deployed ELFs for split receipts and nine for unified receipts.
The archive checker rejected edits to the published permit OutPoint, the
stale migration's command digest and one fee collection amount when the
same edit appeared in both assurance reports.

[Replay the paired node histories](../../../examples/ckb-sdk-builder/README.md#replay-a-generated-position-migration-campaign)

#### Tagged dispatch for transaction-absolute actions

The compiler and standalone checker now accept `policy-witness-v1` for
[action-defined coverage](../../CELLSCRIPT_POLICY_WITNESS_ABI.md). The
tag selects the ordinary positional decoder for that action. Absolute Cell
coordinates and explicit checks stay in the selected action body. Fixed-group
variants continue to bind the chosen resource and both exact counts.

Two fixture actions share one Type artifact and have different payload
widths. The paired CKB-VM run compares each action against its single-entry
build using the same inner bytes and absolute positions after an unrelated
Cell. Both dispatches agree on valid transitions, incorrect output data and
extra group members. Tagged dispatch rejects an unknown tag and a missing
payload. The independent checker rejects an action-defined variant that
claims fixed cardinality and a fixed-group variant that omits a count.

Package probes split both Position entries into ordinary and migration
actions using the existing verifier functions. The compiler now admits
read-only transaction operations in retained ordinary helpers and the
one-byte fieldless enum used by settlement. The checker proves the selected
adapter's length-prefixed record transport before a helper can borrow its
bytes. The paired VM fixture exercises this path with equal inner witness
bytes and rejects an incorrect record extent in both dispatches.

Both probes resolved their existing 20-node package graphs. Developer and
Architect emitted byte-identical ELFs for each Position, and standalone ELF
and lowering verification passed. Each artifact was 139,088 bytes.

| Tagged Position probe | CKB BLAKE2b-256 artifact hash |
| --- | --- |
| Export | `e14b0477aba5296ebfbddd47ff0252233d21ca2b53951c9471f9df2e4c4e7091` |
| Import | `7c0f21fb81cdd70880dfb9230f89bf9807d224b6f6313ede4943e56304613f65` |

The CLI encoded an ordinary tagged request in 101 bytes. Re-encoding
the four orders from the signed seed `8231` archive produced equal 364-byte
inner payloads in two distinct 441-byte envelopes. An envelope containing
both records took 870 bytes. The deployed migration compares digests of
both complete entry payloads under a 512-byte bound.

The [Type policy payload reader](../../CELLSCRIPT_POLICY_WITNESS_ABI.md#reading-a-peer-type-policy-payload)
lets each group compare the selected order bytes inside two separately keyed
envelopes under that same bound. The reader shares the dispatcher scanner
and takes the Type Script hash from the same Cell coordinate as the witness.
It checks the selected tag before hashing. A paired CKB-VM fixture
accepts equal payloads with different complete Type hashes and a trailing
witness field. It rejects unequal payloads, the wrong tag or Script hash,
and an envelope that exceeds the declared bound.

Both locked Position probes also passed standalone verification with the
payload reader in the existing migration predicate. Each probe emitted a
140,608-byte ELF and generated TypeScript builders verified against the
package lock.

[ProtocolBundle admission](../../CELLSCRIPT_PROTOCOL_BUNDLE.md#tagged-type-groups)
now binds a tagged action claim to the canonical witness of its actual Type
Script group. Both assurance modes admit a fixture with two groups sharing
the same code but using distinct Script arguments and tags. They also admit
an output-only group sharing a witness with an input group. An incorrect
tag, Script hash, role, byte count, or generated builder tag fails admission.

The [finance SDK](../../../examples/ckb-sdk-builder/README.md#replay-a-generated-position-migration-campaign)
now selects the single-entry or tagged Position deployment independently of
the split or unified receipt. Each deployment uses the same settlement,
permit, owner commitment, capacity limit, and refund predicates. Tagged
ordinary operations carry only the two coordinates. Tagged migrations carry
the full order in two separately keyed Type records. The replay checks each
record against the exact Position identity before comparing the decoded order.

All eight compiled runs on pinned CKB matched the ten reported commands,
effects, and states for each of seeds `8231` and `4410178`. Four additional
pinned-node runs exercised the existing rejection fixtures with both
dispatch formats and both receipt designs. Each rejected a missing permit,
a lookalike permit, a fee above the order limit, and a redirected refund in
dry run. Each also rejected the stale destination and confirmed the rebuilt
migration and full exit. Paired archive replay checks the signed bytes and
the frozen artifact identities.

### Position dispatch and receipt measurements

The matrix used seeds `8231` and `4410178`, both receipt designs, both
dispatch formats, and both assurance modes. All 16 node runs passed using
CKB at `f7fa4436737756f97a24e254f22c13a36316ecea`, the same application
binary, and the same compiler snapshot
`0x0a7a436bfcd42341bb79577f6487e677fcdd2351cd55c76fc09c26478c29847a`.
Each assurance pair produced byte-identical Position ELFs and identical
signed transaction hashes for all ten steps. For each seed, all four
dispatch and receipt combinations agreed on every command, effect, and
successor state.

Eight solvency reports passed, each with 15 frozen ProtocolBundle replays.
The archive checker rebuilt 120 bundles against the signed transactions
and checked witness selection, permit, signer, asset, fee, and capacity
requirements. The comparison accepted four pairs holding receipt design
fixed and four pairs holding dispatch fixed. Each pair matched the opening
and closing ledgers and rebuilt the first stale order with its signed
command intact.

| Comparison | Matched operations | CKB cycle estimate change | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: |
| Tagged dispatch on migration | 16 | +21,224 to +83,638 | +106 | +106 |
| Tagged dispatch on fee collection | 8 | −21,436 to +19,313 | −287 | −287 |
| Unified receipt on rebalanced migration | 12 | −121,271 to −84,074 | −387 | −44 |

The tagged artifact gives an ordinary Position update a two-coordinate
witness and a migration its own typed command. The two migration envelopes
each include the Type identity and tag and are checked within the 512-byte
bound. The tagged Position ELF was 141,096 bytes, compared with 137,568 to
137,608 bytes for the single-entry ELF. The unified receipt reduces rebalanced
settlement costs under both dispatch formats. The application integration
uses named artifacts in `Cell.toml` and a frozen package build.

## DeFi roadmap final acceptance

The final campaign ran ten affected lanes in Developer and Architect mode
from CellScript commit `c3c99403c016dec71565812b170dac4941fb760a`. All 20
private-node runs used the same application and compiler binaries, CKB
0.207.0 at `f7fa4436737756f97a24e254f22c13a36316ecea`, and CKB SDK Rust
v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Each run retained
an unchanged compiler snapshot.
[Final acceptance scope](https://github.com/CellScript-Labs/CellScript/issues/79)

- **Pool discovery.** Both multi-pool receipt designs recovered the same
  origins, reserves, ordered quote and signed settlement through a node
  reorganization. Origin reuse read zero origin blocks on the first branch,
  after rollback and on the replacement branch. The full scans read 34,
  31 and 35 blocks respectively. The solvency checks replayed both signed
  histories through the pool, Position and wallet Cells.
  [Catalog fixture](#catalog-origin-reuse-across-a-chain-reorganization)
- **Commands and intents.** Paired replay reconciled the ordered batch,
  both Position migration receipt routes and both nonce-race winners
  against the signed Cells. The one-operation case passed preflight,
  the eight-operation settlement confirmed, and the zero- and
  nine-operation receipts and failed selected rebalance were rejected.
  The revoked or already consumed intent candidates stayed rejected.
  [Command fixtures](#signed-command-boundaries-and-competing-nonces)
- **Time, prices and Positions.** Both temporal runs met all six lower
  bounds and included the historical HeaderDep control after the local
  cutoff. Each temporal run derived its timestamp thresholds from its
  own node. Wallet deadline replay matched the already signed relay
  controls. Both concentrated receipt designs recovered price observations
  through rollback and re-inclusion. Their shared Position observers
  returned the exact restored Cell and both subscribers received the
  rollback. Decoding the signed closure transactions independently
  reconciled the original capacity, the refund and the transaction fee.
  [Recovery fixtures](#time-price-history-and-position-recovery)

The paired admission checks completed 54 Developer frozen-source bundle
replays and independent production verification of 74 Architect ELF
instances. The two solvency reports each reconciled 20 committed balance
sheets and six rejections with no ledger advance.

Each resource measurement below uses cycles, serialized transaction bytes
and witness bytes. The listed fixture ceilings are checked at admission.

| Settlement | Cycles | Transaction bytes | Witness bytes | Fixture ceilings in the same order |
| --- | ---: | ---: | ---: | --- |
| Two-pool Position batch, partitioned | 17,065,443 | 18,121 | 8,624 | 28,000,000 / 20,480 / 13,312 |
| Two-pool Position batch, complete replay | 19,827,878 | 18,121 | 8,624 | 28,000,000 / 20,480 / 13,312 |
| Eight-command batch | 9,005,174 | 8,971 | 4,662 | 16,000,000 / 14,336 / 10,240 |
| Rebuilt Position migration, split receipt | 5,019,523 | 10,810 | 5,063 | 12,000,000 / 16,384 / 8,192 |
| Rebuilt Position migration, unified receipt | 4,914,807 | 10,423 | 5,019 | 12,000,000 / 16,384 / 8,192 |
| Re-included closure, two receipt Types | 1,692,623 | 889 | 129 | 1,900,000 / 1,800 / 256 |
| Re-included closure, one receipt Type | 1,692,443 | 852 | 129 | 1,900,000 / 1,800 / 256 |

The signed-intent admission check recorded 7,796,422 cycles, 3,400
transaction bytes and 413 witness bytes for the rebuilt detached intent.

The node report identities below bind the evidence to the retained runs.

| Node lane | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| `concentrated-multi-position-batch` | `f26dacf69604dba0e701c47d888f25405f948194973543cd5b88efacc77852b5` | `6e1b16d4a74c3077ffd51b15b12d63dd8aa89ac85ef5d24176d1b5055804bbbb` |
| `concentrated-multi-position-batch-replay` | `f711e751dc1f313fb84d0040fb455e46103b3e628d890a2e45683b3c66e9e539` | `853c4d8779623468f5c636b2faa7c0da278e8e4019adf3c15ac767596a881270` |
| `concentrated-ordered-batch` | `e516487d33337200f16274abffb6872dfc19535e81774efd18a0e2b1892ea17d` | `af868ecd0cc5f9a11cd75ee84aaecda87685471fa0e71d91cd691a34d1a2e0ba` |
| `concentrated-position-migration-split` | `8a6f3a86f905dc931a57dd57da28eeb4d90b7fc7ea86f41d7606a9a001124801` | `a6664559fc603194854f966be8e6ed261983a66d4dfaf78939a1f00dbd3ee619` |
| `concentrated-position-migration-unified` | `ce54474463f8192b8ad05a0417d14e95466197ec70942f56e6953d42cb6f9eb5` | `3adcdb6398c5736dea08d3eff9fe2b08fab251728e39a329046ddc52d9d65a52` |
| `signed-intent` | `72d96e6a6a362e77f9e774550dba12a5cf116cf63b16dae739ae77de27ef238b` | `df3e76f13a4bfc6e1f4e2f8422e18270d952985a3a085efd753ddecac7eaa417` |
| `concentrated-pool` | `274206261d49836a5476af269911c83f3756565f5cc0cf809fff7902241b6c39` | `32be08bc87c3ec06ed0e7281521f355abef77da4056f9d40c187527bb3cc9457` |
| `concentrated-unified` | `496953399ead220c18f00922f7b1152e22d05fd26dcf9343adb9e85488f1a738` | `a5f84919f4d9cec023a929e4bbdc30dec1d07c80d6815d56f7b07db24ef7ca63` |
| `wallet-deadlines` | `e2adc8b0d410dc71fae8b54c221064af497cbc502d456abea2f43b1a270ec324` | `84f433bf4aa53eb579c3a329f46a9d07da3345130194be5eedc98fe08ab190c5` |
| `temporal` | `bc48650dfc72fded7b777b05d89802febc7fdf41e92b425640c8ea8a060407ac` | `0cf126984b2ae9ba8a837669ac502c9efca88ceea1c2731b74d14b5638ced54f` |

The solvency report SHA-256 digests are
`0330ba57b07884569d5ed4fc981384ff6b8546f4239dcef600d6383e882abeb9`
for partitioned verification and
`a2def4b424b5373d563421682dd04dd7a7bf8eb29fd74c7c0655ef37a3b175a3`
for complete replay.

## DeFi acceptance after the Recipe migration

The paired acceptance ran from CellScript
`2055a930f4f04c629f09c78faed5c32e8a9104b1`, with CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Both modes used the same
finance application and compiler binaries. Each run kept its compiler
snapshot intact. The fourteen pairs cover the ten roadmap acceptance
lanes, three additional concentrated wallet settlement lanes, and the
non-financial Work Order. The paired checkers replayed 74 frozen
Developer bundles and independently verified 98 Architect ELF instances.
[DeFi roadmap](https://talk.nervos.org/t/cellscript-roadmap-expanding-the-frontier-of-ckb-native-defi/10936) · [FIN-29](https://github.com/CellScript-Labs/CellScript/issues/79)

### Catalog and signed settlement

Both two-pool receipt designs compared full discovery with creation
coordinate reuse on the orphaned branch, after rollback and on the
replacement branch. The recovered pool and reserve identities, quote
and final signed settlement agreed. Reuse read zero origin blocks at
each checkpoint, compared with 34, 31 and 35 for full discovery. These
counts exclude the shared Cell index replay. The SDK selects reuse for
creation records whose coordinates are proved at the retained common
block. The bounded scan handles the remaining origins.
Each independent solvency run reconciled 20 committed checkpoints and
six rejections. [Catalog recovery](#catalog-origin-reuse-across-a-chain-reorganization)

The four-wallet Recipe admitted the one-command preflight and settled
all eight commands. The zero- and nine-command candidates and the
failed selected rebalance were rejected. Both Position migration receipt
designs rebuilt the original command after the destination predecessor
changed. The signed intent replay covered execution winning the nonce
race and revocation winning it. The independent checks reconciled the
resulting wallet, pool and Position balances from the signed Cells. The
rebuilt detached intent used 7,796,422 cycles, 3,400 signed bytes and 413
witness bytes. Three dry-run controls used a different canonical HeaderDep
from each node. Their other raw transaction fields matched, and both nodes
reported the expected rejection. [Signed command fixtures](#signed-command-boundaries-and-competing-nonces)

### Chain time, wallet deadlines and observations

The six absolute and relative `since` cases met their lower bounds on the
pinned node. The absolute timestamp candidate and the historical
HeaderDep control each used values derived from their own node. The
historical HeaderDep control still entered a block after the wallet's
local cutoff. The wallet deadline governs the wallet's own construction
and submission decision. The relay controls showed what happens when
an already signed candidate reaches the node.

The reader rejected observations beyond the caller's maximum coverage
age and returned `SnapshotChanged` when a quote from the previous branch
was checked against the replacement tip. The price replay recovered the
rollback checkpoint and the replacement observation. The rollback
notified both Position subscribers. Re-inclusion notified the subscriber
whose Position was spent. Subscription delivery is an off-chain view of
the indexed chain at application-selected tips. The independent check
traced the signed closure to its predecessor, refund output and network
fee. [Time and recovery fixtures](#time-price-history-and-position-recovery)

### Composition and resource evidence

The wallet Recipes reconstructed six existing fixtures, matching 198
signed commitments and eight dry-run rejections per mode. They preserved
the physical inputs, receipts, fees and signed outputs. The Work Order
checked a separate producer and two readers in a single signed
transaction. Its nested allocation split ten units across two
outputs and bound the readers to the same typed result. The layout and
result bindings used the ordinary ProtocolBundle and the actual
executing Script groups. The fixture's planning outcomes apply to its
bounded roles and explicit resource inputs. [Recipe design and bounded planning](../../CELLSCRIPT_RECIPE_DESIGN.md)

The broader regression at `7dff15783da85e7d642bf5ae498538161875013d`
ran 68 pairs and recorded 1,448 commitments per mode. The Developer
reports carried Recipe evidence on 677 commitments across wallet,
range, Claim, Hook, accounting, intent, routing and migration fixtures.
Its fee regressions reconciled both custody models and both extension
deployments. Fiber's separate CKB
0.210.0 fixture checked four fills and the signed inventory rebalance
against its actual channel-closing outputs. [Fee, Claim and extension evidence](../../CELLSCRIPT_RECIPE_DESIGN.md#concentrated-fee-policy-and-extension-settlement) · [Fiber RFQ and inventory evidence](DEFI_FIBER_RFQ.md)

| Settlement | Cycles | Signed bytes | Witness bytes | Fixture ceilings in the same order |
| --- | ---: | ---: | ---: | --- |
| Two-pool Position batch, partitioned | 17,065,443 | 18,121 | 8,624 | 28,000,000 / 20,480 / 13,312 |
| Two-pool Position batch, complete replay | 19,827,878 | 18,121 | 8,624 | 28,000,000 / 20,480 / 13,312 |
| Eight-command batch | 9,005,174 | 8,971 | 4,662 | 16,000,000 / 14,336 / 10,240 |
| Funded pool genesis | 2,219,295 | 3,108 | 237 | 5,000,000 / 4,096 / 512 |
| Delegated payment | 7,009,820 | 7,115 | 3,753 | 9,000,000 / 12,288 / 8,192 |
| Credit forfeiture | 7,083,877 | 7,131 | 3,769 | 9,000,000 / 12,288 / 8,192 |
| Rebuilt Position migration, split receipt | 5,019,523 | 10,810 | 5,063 | 12,000,000 / 16,384 / 8,192 |
| Rebuilt Position migration, unified receipt | 4,914,807 | 10,423 | 5,019 | 12,000,000 / 16,384 / 8,192 |
| Re-included closure, split receipts | 1,692,623 | 889 | 129 | 1,900,000 / 1,800 / 256 |
| Re-included closure, unified receipt | 1,692,443 | 852 | 129 | 1,900,000 / 1,800 / 256 |
| Work Order split | 1,663,569 | 1,564 | 149 | 5,000,000 / 2,048 / 256 |

### Archive identities

Both modes reported the same application and compiler BLAKE2b hashes.

- Application `0xcf0d7f48d354b77750bfc3bcb2ecbab9fd7d0cfef2be241a8ae90dee1f8660b5`
- Compiler `0xcebfdbe592b5a022b1fbb8115aeb0deb3ceb44a6ac78e874e7cc3a2e59aec9b2`

| Node lane | Developer report SHA-256 | Architect report SHA-256 |
| --- | --- | --- |
| `concentrated-credit-forfeiture` | `324b3f8f1694c67b2588e421aa9ad7f696428a70ab1cccf68161295842644320` | `6faf22f2d1ff6f4c2fdd8241570f45eb383fc52c2ed3a594d029ffce121b3fd5` |
| `concentrated-delegated-payment` | `132f8a2e9cd6f5590b18917f03cd809228a8938eb3032ee8275a467a895ec8d5` | `28f2de9fab81258264c7b43608cce32a2f2e1dea0579be589d048c3ddcf87d68` |
| `concentrated-funded-genesis` | `34ea68a856253fe862f3a1ef344fe97fdbb7a418c322f9da1e0f50f7ac62f24e` | `32bc728749acdd3d7e048f6e0a7e3ee76dc6bbb216956ba6779d77f0bf4a58f4` |
| `concentrated-multi-position-batch` | `b9e6e40ded121bfc8b2442533241c8bb9ad32a075e00d7c4e8617477d0d83583` | `3f6f7c55c28a6fce903df420e7208f386d8b934c368dd6bc64269e7645493b37` |
| `concentrated-multi-position-batch-replay` | `de565b2be90452b9aab521a376b9d4fe914d77fe0b5cef5bec91f746725d9b05` | `6b2b5145f77e14182d442ae1f578c64a481784bc17a738d5d14c07309d121878` |
| `concentrated-ordered-batch` | `46b2bee08602bffa67eeaa764345d3fdb179a791ed5f5e1e40cc6b566101ac17` | `9ea8e6ef23cbb1d6faaff7cfbec5e1a92bb219a33877bee5d97a41d0c38971cd` |
| `concentrated-pool` | `4d181e376673237f24c4d55bc1d25746c42bf900bbf813f65b309405f193f32d` | `fac19a07ba0137c400a14c49b3e770d8502fa29c41ea1e9d40bf2cbab142bb16` |
| `concentrated-position-migration-split` | `5ce7224cce833383e6ca6dffe364097f82f5c69232a3c742a44c17cbc7cd9afc` | `3d5a72fd42ae451e9ee899bb80d9c9f95ed35eba8592e5040eb02df62b4123a6` |
| `concentrated-position-migration-unified` | `787d8b0e9b584608072b695b228f5a912c2415b5ff591a27e1a3943a79cc3f62` | `153c3fb849ff732d50a601bc1d750dbac8759a523916b0dda253158ff1334271` |
| `concentrated-unified` | `b7a322f5036347f92977ef1f9e29f1bf2a931fcec44b3550f49d78cd400f7126` | `ffe5f78cf9f4f9b84f66ab9fe499ff329ee03eb06a535ec8fab67d17b14c62f8` |
| `signed-intent` | `766ad430ca4a54af9b78153fab1df499d41dbac46d07087bd50c3c49db4d3a1d` | `98d5dce94285176448b203dfa3e309fb98b9cc6a54bc54584be1338dc33a4778` |
| `temporal` | `39e8d8053db78d1c0f35204637f10fda922c3bf39e4f610c923cb44b111c8a62` | `ac25e18cd43a3c578e5e0dba671bd2079ed6bc3009c498a36fc7fc8c032d3ec5` |
| `wallet-deadlines` | `db5063db56b8850396dc50eebaad8e184ea11b34e10566c0947761dbd5a6bf2c` | `eeeed7470ce42fa5e378dffcd281b1cb121da309497d1030698774e80a111487` |
| `work-order-recipe` | `e52e74a36635d61a2d3f16eb15edabba1a85d274d21422d78ca7e6c9e976f9a4` | `391e0663dd543130d4c086608ed4c0bcc707ac2276eea6fa58fe279e30aeb9fc` |

The independent catalog solvency report SHA-256 digests are
`c1ce16e7c05512387d0f60ddcb462aa2436d562eebc2bf22454e76fb0396849c`
for partitioned verification and
`4ea8afaebe2a66e34335c1e25c017785a754c04e6c2a8bce91d8b25c4acd1460`
for complete replay.
