# Declarative Recipe composition

Recipe is a developer-facing description of the business Actions needed to
construct one CKB transaction. Its output is a concrete ProtocolBundle that
uses the existing artifact admission, transaction materialization and wallet
signing path. The finance SDK already derives Script groups, physical claims
and witness fields from a completed transaction. Recipe moves the choice of
Actions, resource bindings and required results ahead of that step.
[ProtocolBundle contract](CELLSCRIPT_PROTOCOL_BUNDLE.md) · [Current finance bundle builder](../examples/ckb-sdk-builder/examples/finance_node/bundle.rs)

## Actions and their results

A Recipe names Action instances and their required children. Each executing instance
selects a concrete entry through its existing package, artifact and deployment
identity. The compiler-generated interface and checked typed roles supply
the names and schemas available to that instance. A parent can require
named results from its children. Separate dependencies let more than one
instance refer to the same predecessor or verified result.

The parent and child relation expresses the operation's business structure.
The dependency graph determines which logical values must be resolved first.
For example, an intent settlement can require one pool swap and one wallet
payout. The swap's computed payout constrains the same physical output
that the wallet payout observes. The swap quote remains the responsibility
of the existing domain math. A business Action can also project into a
component of one already supported group entry, such as a row of an ordered
settlement tape. That projection needs evidence from the concrete entry
and its decoded plan or receipt.

Canton's exercise nodes carry required consequences and an exercise result.
The corresponding CKB projection selects live inputs, final outputs,
witness fields and the actual executing Script groups. A business
intermediate value can exist inside a computation. Only terminal values
with physical Cell roles become CKB outputs. Existing compiled entries
and Script groups retain their interpretation of local authorization.
[Canton exercise nodes](https://github.com/digital-asset/canton/blob/main/community/daml-lf/transaction/src/main/scala/com/digitalasset/daml/lf/transaction/Node.scala)

## Resolution contract

1. Load the existing checked artifact evidence and select each Action.
   Read typed roles, layouts, ProofPlan and EffectFacts from the admitted
   sources. Bind each logical value to its compatible resource, schema,
   Script identity and lifecycle role.
2. Resolve the finite candidate inputs and the required aliases,
   disjointness, exact positions and amount allocations. Shared reads can
   refer to one Cell. An exclusive amount has one allocation, even when
   several predicates observe its containing Cell. Retain the checked
   role or explicit application relationship behind each binding decision.
3. Build the existing ordered transaction skeleton and its witness,
   dependency and policy claims. Retain which Script group or verified
   entry result discharges each required child. A result from another
   group needs the exact physical binding available to that path, tied to
   the concrete producer Script, CellDep, operation and consumed bytes.
4. Apply the applicable ordinary ProtocolBundle assurance mode. The CKB
   adapter resolves the actual live inputs and artifacts, and the signed
   transaction exercises all executing groups. The planning report records
   its resource bounds separately from the measured node resources.

Matching, cardinality, exact positions and bounded integer allocations
are the first decision fragment. Report a compatible assignment, a
conflict with its relevant inputs, or unknown for an opaque predicate
or an unsupported dynamic role. Within this
fragment, a construction fits only if the resolved Cell, witness,
dependency and cost bounds also fit the selected fixture profile.
An exit path requires explicit transitions, an initial state, finite
horizon and named external assumptions. A one-transaction plan by itself
establishes one-step feasibility.
See [checking a fixed role assignment](CELLSCRIPT_ROLE_ANALYSIS.md) for the
executable fragment and the boundary of a static result check.

[#109 role compatibility](https://github.com/CellScript-Labs/CellScript/issues/109) · [#110 resource feasibility](https://github.com/CellScript-Labs/CellScript/issues/110) · [#133 producer results](https://github.com/CellScript-Labs/CellScript/issues/133)

## Ordinary pools and escrowed orders

An ordinary pool Recipe binds the state and both reserve Cells to the
wallet exchange, the LP share group when present, and change. It covers
pool creation, swaps in both directions, fixed-fee exact-input and
exact-output swaps, proportional deposits, and partial and full LP
redemptions. An order Recipe binds the order and escrow to the maker and
taker proceeds. It covers opening, partial and final fills, cancellation,
and the capacity refund on a final fill. The SDK keeps the existing quote
arithmetic and entry witness encoders for both families.

The application compares every Recipe candidate with the corresponding
ordinary builder before signing. In the operations fixture, losing
candidates still reach node preflight. An unsigned requote rebuilds from
the actual successor Cells with new funding and a fee higher by one shannon.
After the controlled RPC timeout, the node commits the original signed
swap. A rollback removes that inclusion, and the node includes the exact
same signed transaction on the replacement branch. The independent ledger
posts the swap once.

All six pairs ran from CellScript commit
`b66beaf603aa365a94f1c76c2f3b0142e9b62acb` on CKB
`f7fa4436737756f97a24e254f22c13a36316ecea` with CKB SDK Rust v5.1.0
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Both modes matched the
historical signed transactions, resolved inputs, available node cycles,
transaction and witness sizes, and ELF inventories.

| Lane | Node commitment records per mode | Ordinary Recipe records per mode | Developer bundle replays | Architect ELFs checked |
| --- | ---: | ---: | ---: | ---: |
| `operations` | 22 | 15 | 14 | 10 |
| `pool-route` | 23 | 5 | 12 | 7 |
| `complete` | 57 | 18 | 31 | 10 |
| `complete-c4` | 60 | 18 | 31 | 10 |
| `fee-tiers` | 23 | 15 | 16 | 7 |
| `lp-portfolio` | 12 | 4 | 4 | 7 |

The baselines use `791bec9f6` for `operations`, `complete`, and
`complete-c4`, `c8756504f` for `pool-route`, `1ab8e1a2d` for
`fee-tiers`, and `d56225779` for `lp-portfolio`.

The operations and LP portfolio commitment totals include one re-inclusion
each. The operations run deploys eight of the ten compiled ELFs. The
settlement and allocation ELFs are used in the composed-order lanes. The
LP portfolio Recipe covers opening, deposit, and both redemptions. Its observer also follows the existing share transfer through
rollback and re-inclusion. Across the listed ordinary Recipes, the measured
maxima were 3,147,824 CKB-VM cycles, 3,235 transaction bytes and 357 witness
bytes. The paired ledger checks a ceiling of 6,000,000 cycles, 4,096
transaction bytes and 512 witness bytes for those Recipes. Run
`cellscript-tools check-finance-solvency` on the matching Developer and
Architect run directories to reproduce the ledger checks.
[Ordinary finance roadmap](https://talk.nervos.org/t/cellscript-roadmap-expanding-the-frontier-of-ckb-native-defi/10936) · [Paired checker](../crates/cellscript-tools/src/finance_assurance/solvency/ordinary_recipe.rs)

### LP holdings and shared pool genesis

The LP portfolio transfer binds one share input to the sender's retained
shares and the recipient's shares. The merge combines two live share Cells
of the same holder and LP Type into one Cell. Both use the existing LP entry
and an explicit fee input and change output. The observer follows the same
signed transfer through rollback and re-inclusion. The ledger checks both
holder balances and posts the transfer once.
[Share holdings Recipe](../examples/ckb-sdk-builder/examples/finance_node/share_holdings_recipe.rs)

The route, direct-order, Claim, Signed Intent, and policy-migration fixtures
use the same genesis layout as an ordinary pool opening. The genesis
Recipe binds the controller selected by each fixture and the two LP
outputs, including the locked minimum. The native CKB pool uses the same
layout with a capacity-funded wallet and reserve. The paired checker
recalculates the initial LP supply and reconciles both wallet debits
against the signed Cells.
[Pool Recipe](../examples/ckb-sdk-builder/examples/finance_node/pool_operation_recipe.rs) · [Shared pool checker](../crates/cellscript-tools/src/finance_assurance/solvency/shared_pool_recipe.rs)

Thirteen Developer and Architect pairs used application commit
`531d062332c16b96bc5461629a3f23015d64e079` and the same CKB and SDK
pins as the ordinary pool campaign. Each mode recorded 317 commitments,
including 27 Recipe records added by this change. This count includes
the replacement inclusion of the LP transfer. The campaign matched the
baseline signed commitments, resolved inputs, available execution
cycles, and ELF inventories. The deliberately wrong-header controls
compared refusal outcomes using each node's own canonical header.

The new Recipe settlements used at most 3,021,094 CKB-VM cycles,
3,272 transaction bytes, and 357 witness bytes. The paired portfolio
ledger recorded eleven postings from twelve commitments and preserved
the sender's 18,960 shares after transferring 2,400 to the recipient.
The recipient's final redemption closed that holder's position.

## Native wallet operations and standalone Claims

For native CKB and token swaps, the Recipe names the pool predecessor,
both reserves, both wallet assets and the fee change. The pool controller
gets its state coordinates from the planned slots. The existing quote
supplies the wallet and reserve amounts for both directions and both
amount modes. Liquidity provision and withdrawal also select the LP
Type group. On a partial withdrawal the wallet payout requires the
remaining share output. On a complete withdrawal it requires the burn
recorded by the LP action.

The Claim lifecycle uses the same layout and group admission path.
Opening selects the created vault. A deposit binds the vault successor
and issued ticket, and a transfer binds the recipient and remainder
from the spent ticket. Redemption binds the spent vault and ticket to
the payout and residual holding or storage refund. Native backing
travels in the vault Cell. Typed backing occupies its own reserve Cell.
The two-asset exchange places two redemption legs in one Recipe and
requires both payouts. Each leg derives the witness coordinates for its
vault and ticket separately.
[Native pool Recipes](../examples/ckb-sdk-builder/examples/finance_node/native_pool_recipe.rs) · [Claim lifecycle Recipes](../examples/ckb-sdk-builder/examples/finance_node/claim_lifecycle_recipe.rs)

Both lanes ran in Developer and Architect mode from CellScript
`d00ab83f76e8ea3c65cd7162dfbabc8ecaf7784f`, with CKB at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The corresponding
baseline used CellScript `0d669073223797d8f7bd6b16405a4151f75c1b9f`.
Every signed transaction, observed input Cell, deployed ELF hash and
transaction-pool cycle measurement matched its baseline.

| Node lane | Signed commitments per mode | Recipe transactions | Peak Recipe cycles | Peak signed bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native pool | 22 | 11 | 3,098,554 | 2,810 | 329 |
| Backed Claims | 27 | 15 | 3,965,590 | 3,429 | 394 |

The wallet and LP transitions kept the 5,000,000-cycle ceiling. Claim
transitions kept the 7,000,000-cycle ceiling. Both use limits of 8,192
signed bytes and 1,024 witness bytes. The independent solvency check
replayed the complete signed histories. It also replayed 16 and 19
frozen Developer bundles, respectively, and verified seven Architect
ELFs in each lane.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Native pool | `ea0bac400c148d2ad79afa399193c7a6527456bc808613b7009a436294eedb59` | `e365811d319c13296333f3ddc0c58d4ecee4c8cd7119c1d7afabf62c68be182e` |
| Backed Claims | `249aecf817844a70dc95dd68ec8db628363d0424c51a89be35283fb92b42e1d8` | `ec57a0495b93b5e4c19c1a3c6879708603c2f44f4baa82a44a67050b3a8ebabe` |

The same revision passed the generated native Claim campaign at seed
8231, with 54 signed commitments and 16 Recipe transactions per mode.
The independent ledger replayed all campaign postings, 39 frozen
Developer bundles and seven deployed Architect ELFs. The CKB-VM
campaign test also passed for seeds 8231 and 4410178. The mixed native
swap and sweep recovery fixture replayed 26 signed commitments and
two rejected candidates. It reproduced 14 Developer bundles and
verified seven Architect ELFs. The generated campaign report SHA-256
digests were
`7aff9431c007994a2695cfeec61641b888d39ef98c7087af0f0125fb4133a1b4`
for Developer and
`6fc26106e3d61f8e614b89b2d1a741c866defa3da906eea8c92159e8c3a9592e`
for Architect. The recovery solvency report SHA-256 was
`0926e86d941464d5a3223a166d971d6aec24c33ea3156e4ecf08103e9461303e`.

### Native pool storage and retirement

Storage Recipes bind the page, wallet funding fragments, and change.
Opening and expanding the page read an exact pool-state CellDep. The
independent checker reconstructs each revision and snapshot hash from the
signed pool state, checks that expansion retains the first snapshot, and
reconciles the page's occupied capacity. The fixture opens at 198 CKB,
expands to 238 CKB, contracts to 198 CKB, and refunds the page capacity on
close. Re-inclusion preserves the original signed close and refund OutPoint.
[Storage Recipe](../examples/ckb-sdk-builder/examples/finance_node/native_pool_storage_recipe.rs) · [Storage checker](../crates/cellscript-tools/src/finance_assurance/native_pool_storage.rs)

The staged retirement Recipe drains both reserves, burns the remaining
minimum shares, and creates the pool marker. A second Recipe spends that
exact marker and refunds its capacity. The atomic Recipe spends the pool
state during the drain. The independent ledger reconciles the same
pre-fee amounts and wallet funding for both designs. The staged exit
pays two transaction fees and the atomic exit pays one. The node
re-includes the same signed drain and release transactions on the
replacement branch where applicable.
[Retirement Recipe](../examples/ckb-sdk-builder/examples/finance_node/native_pool_retirement_recipe.rs) · [Retirement ledger](../crates/cellscript-tools/src/finance_assurance/native_pool_retirement.rs)

The three Developer and Architect pairs ran application commit
`d2531a1b9a8d3173952c38a48b6b0076e9a54a7e` with the CKB and SDK pins
above. Each mode matched 29 signed commitments against the baseline at
`531d06233`, including input Cells, available node cycles, and ELF
inventories. The 13 newly composed commitment records per mode include
four re-inclusions. The Recipe commitments stayed within the fixture
limits of 5,000,000 cycles, 8,192 transaction bytes, and 1,024 witness bytes.

### Claim principal in single-pool settlement

The constant-product swap Recipe requires the principal released by a
native or typed Claim. The release binds the vault and ticket Type
groups. The pool Lock consumes the released principal in the same
transaction, and the wallet receives the quoted asset. The liquidity
Recipe requires one principal from each of two Claims. The LP Type
group consumes the funded pool successor and issues the shares required
by the root Action.

The existing quote and witness encoders use the Recipe's named input
and output coordinates. The generated campaign also builds joint
closure of the native and token vaults through the paired redemption
Recipe. Each vault retains its own payout and residual or capacity
return. The builder compares unsigned and signed serialization with the
positional construction before node admission.
[Claim-funded pool Recipe](../examples/ckb-sdk-builder/examples/finance_node/claim_pool_recipe.rs) · [Claim lifecycle Recipe](../examples/ckb-sdk-builder/examples/finance_node/claim_lifecycle_recipe.rs)

The node runs used CellScript `be15764a0548968598783a70db33fe58211d995c`
with CKB and SDK at the pins above. The signed baseline is CellScript
`d00ab83f76e8ea3c65cd7162dfbabc8ecaf7784f`. Both modes reproduced the
signed transactions, observed inputs, transaction-pool cycles and
deployed ELF hashes. The fixed native pool ran both exact amount
modes with each backing asset. The backed Claims fixture swapped
in both directions. The two-Claim deposit spent
1,000 and 4,993 units of the underlying assets and issued 2,234 LP
shares. The generated campaign at seed 8231 added 16 Claim-funded
swaps and two joint vault closures.

| Node lane | Signed commitments per mode | Total Recipe transactions per mode | Added Recipe transactions | Peak added cycles | Peak added signed bytes | Peak added witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Native pool | 22 | 15 | 4 | 3,362,547 | 3,316 | 401 |
| Backed Claims | 27 | 18 | 3 | 3,895,219 | 4,503 | 505 |
| Generated native Claims | 54 | 34 | 18 | 3,370,235 | 3,316 | 401 |

The added paths use ceilings of 7,000,000 cycles, 8,192 signed bytes
and 1,024 witness bytes. The independent solvency checker reconciled
all three signed histories, including both campaign closures. It
replayed 16, 19 and 39 Developer bundles from frozen sources and
verified seven Architect ELFs in each lane.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Native pool | `4b748c5ccf787b960ef2b7ec591903d216cf56f3266868e5289a50aa6b2f9934` | `9ff1ef0ea1a64806dbb1bf86f9d69f2c0d485e1a252d9005fc796eea5351e999` |
| Backed Claims | `176cd268b8445acd9444dbc7bf56d1f186356a1f9fa68eb6628208f63dbaa153` | `a568d2d415f28e670d87555255954b7d066afc253866b5ba16857c7ee49b89b8` |
| Generated native Claims | `bba8ea65196741a963cd1392ee29e320f1ad02ff44395e9d0b6e52c787b4083c` | `af8eb788b2bad116050ae6c6f11047322645c7a6251a42a692967dc5b1c09e7a` |

## Claim swap implementation

The SDK's `claim-swap-batch` lane builds both sequential settlements and
the two-owner atomic settlement from a Recipe. Each exchange requires a
Claim redemption and a pool swap. Their named slots determine the ordered
inputs, outputs and witness coordinates. A plan tracks the physical
layout and the required result order independently. The existing quote
and witness encoders fill the slots.

Each executing Action selects an entry and the deployed Script at a
named slot. The plan checks these projections against the admitted
ProtocolBundle. In the two-owner case, substituting the first holder's
Claim Type for the second holder's Type fails this comparison even
though they share the same verifier ELF. The SDK records the Recipe
and layout alongside the checked bundle hash and the reference signed
transaction hash.

This path uses explicit bindings. Its result references identify named
output slots.
[Claim swap reproduction and paired oracle](../examples/ckb-sdk-builder/README.md#atomic-exact-output-claim-swaps)

Both node runs used CellScript `e47b702bec532cea302e18e5441fa866bd099d30`,
CKB 0.207.0 at `f7fa4436737756f97a24e254f22c13a36316ecea`, and
CKB SDK v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
All three settlements committed in Developer and Architect modes. Each
signed transaction reproduced the original builder byte for byte.
The paired assurance command reconciled the independent ledger, replayed
15 Developer bundles from frozen source and verified 9 Architect ELFs.

| Settlement | Signed bytes | Witness bytes | Tx-pool cycles |
| --- | ---: | ---: | ---: |
| Sequential A for B | 3,458 | 401 | 3,381,234 |
| Sequential B for A | 3,527 | 470 | 4,993,126 |
| Atomic two-owner batch | 6,301 | 786 | 7,069,809 |

The signed batch hash was
`0x3f69211256a974ac38ef379596e26c4221ea387f516b547925096715c3dc686c`.
The existing caps are 12,288 bytes, 2,048 witness bytes and 10,000,000
cycles for each transaction. The two legs paid out 301 and 276 units and
debited 202 and 187 units from their respective Claims. Both settlement
orders left 398 and 413 units in the residual Claims. The atomic
transaction paid 1 CKB in fees and the two sequential transactions paid
2 CKB together.

## Mixed Claim and wallet settlement

The `mixed-claim-swap` lane uses the same Recipe builder as the two-Claim
batch. The atomic Recipe requires the Claim exchange and a separate
wallet-funded pool swap. The sequential comparison gives each exchange
its own Recipe. Both layouts bind the live input Cells and quoted outputs
by name. The existing Claim and wallet encoders place their witnesses at
the indexes returned by the layout.

The shared submission path checks the admitted Script projections and
compares signed bytes with the original builder before submitting.
The paired oracle checks the recorded Recipe against the checked
ProtocolBundle and derives the actual debits, balances, reserves and
retained capacities from the signed Cells.
[Mixed swap reproduction](../examples/ckb-sdk-builder/README.md#mixed-claim-and-wallet-swaps)

The Developer and Architect node runs used CellScript
`5be5f17efe9414f02af6201e8dc9beeccdc21122`, CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea`, and CKB SDK v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The three committed signed
transactions matched the original mixed swap builder byte for byte.
The input Cell observations and measured tx-pool cycles also matched.
The mixed swap oracle reconciled the independent ledger, replayed
11 Developer bundles from frozen source and verified 9 Architect ELFs.

| Settlement | Signed bytes | Witness bytes | Tx-pool cycles |
| --- | ---: | ---: | ---: |
| Sequential Claim swap | 3,458 | 401 | 3,349,844 |
| Sequential wallet swap | 2,944 | 398 | 4,685,961 |
| Atomic mixed swap | 5,718 | 714 | 6,639,948 |

The atomic transaction hash over the signed serialization was
`0xdb396ceb8ea263e43fa759ba2cdcc21bf0ea26fbd581beb80002c60a102a4b4d`.
The Claim delivered 301 B for a debit of 202 A and left a residual Claim
of 398 A. The wallet bought 276 A for 187 B and finished with 301 A and
413 B. The atomic transaction paid 1 CKB in fees and retained the
existing transaction, witness and cycle ceilings.

The shared builder also reproduced the earlier two-Claim fixture on
the same commit in both modes. All three signed transactions matched
their archived bytes and tx-pool cycles. That pair passed 15 Developer
frozen-source replays and 9 Architect ELF verifications.

## Native CKB mixed settlement

The native Claim exchange requires a redemption, a pool swap and a
payout-funding step. The last step funds the payout Cell's occupied
capacity and returns the holder's remaining capacity. A separate wallet
swap keeps its own funding, asset and change slots. When a fixture
includes wallet sweeps, each holder's sweep binds its approved input
fragments and names its asset and change outputs.

The same Recipe builder produces the sequential and atomic settlements
and both unsigned drafts in the quote recovery fixture. It derives
witness positions and sweep placement from the layout. The original
builder supplies the byte reference before signing, and the existing
solvency replay obtains the accounting from the signed Cells.
[Native settlement reproduction](../examples/ckb-sdk-builder/README.md#native-claim-and-wallet-swaps)

Developer and Architect ran the three native fixtures from CellScript
`bf696bd10fb9e5a0ae9ab9536cb27f115e4533be` on CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` with CKB SDK v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Both modes reproduced
all eleven signed settlement transactions from baseline
`c112f9ebc7fb3e76db331c733b758427bf68dd93`. The input Cell observations,
capacity reports and tx-pool cycles also matched.
The independent solvency checks passed for all three fixtures. They
replayed 11, 12 and 14 Developer bundles from frozen source,
respectively, and verified seven Architect ELFs per fixture.

| Atomic settlement | Signed bytes | Witness bytes | Tx-pool cycles |
| --- | ---: | ---: | ---: |
| Native Claim and wallet swap | 5,636 | 799 | 8,247,377 |
| Claim close and wallet sweeps | 6,581 | 895 | 8,428,610 |
| Sweeps after repricing | 6,581 | 895 | 8,451,814 |

All three atomic transactions stayed within their existing limits of
12,288 signed bytes, 2,048 witness bytes and 10,000,000 cycles.

The recovery fixture reproduced both unsigned drafts. The old draft
remained unsigned after the competing trades. The rebuilt wallet
purchase paid 558,694,624 shannons for 5,000 tokens, up from 506,570,216
shannons under the same 800,000,000-shannon cap. The Claim payout and
both wallet sweep outputs matched the original approved amounts.

## Concentrated range lifecycle

The generated range campaign builds Position openings, fee collections,
donations and swap-and-reinvest settlements through one Recipe layout.
Pool state and both reserves occupy named predecessor and successor
slots. A Position opening selects its created Type group. A fee collection
selects the spent Position. The existing quote, tick proof and receipt
encoders provide the amounts and witness data.

For a swap that draws on withdrawn principal, the Recipe declares
`withdraw` as a required producer for the swap. The same transaction
reinvests using the swap receipt and, for the split design, its separate
funding receipt. The unified design binds the combined receipt. The
intermediate principal remains in the original signed range proof.
Both layouts place refunds through the wallet roles that require the
reinvested Position result.
[Range Recipe](../examples/ckb-sdk-builder/examples/finance_node/concentrated_range_recipe.rs) · [Campaign reproduction](../examples/ckb-sdk-builder/README.md#replay-a-generated-concentrated-range-campaign)

The paired node campaign used CellScript
`0d669073223797d8f7bd6b16405a4151f75c1b9f`, CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Seed 8231 reproduced
all 44 signed commitments per receipt design and assurance mode from
the earlier builder. Each run constructed 38 of those transactions
through Recipe, including four openings, 24 swaps, six donations and
four collections. Input Cells, measured cycles and deployed ELF hashes
matched the corresponding earlier run. The CKB-VM fixture also ran both
receipt designs for seeds 8231 and 4410178. The independent node
ledger matched all 34 economic postings against the seed 8231 CKB-VM
history and confirmed equal results between receipt designs. Each
design replayed 39 frozen Developer bundles. Standalone verification
checked seven Architect ELFs for split receipts and six for unified
receipts. The cross-design comparison SHA-256 was
`1daef67308deae6cea36cbafcd2104794b3202056a5f07d3f62e76767b8bb28f`.

| Receipt design | Recipe transactions per mode | Peak cycles | Peak signed bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: |
| Split | 38 | 5,055,777 | 10,154 | 6,455 |
| Unified | 38 | 4,949,685 | 9,767 | 6,411 |
| Campaign ceiling | | 10,000,000 | 12,288 | 8,192 |

The fixed `concentrated-pool` pair also ran on that revision. Both modes
produced the same 46 signed commitments, including eight Recipe
transactions for openings, fee collections and reinvestments. The
paired tick and fee checker replayed six frozen Developer bundles
and verified seven Architect ELFs.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Split campaign | `2e1645a5fb88f8a6b054dcb8370d212d2302f72cd40205e57bd62c411e3c1f75` | `94b670340f01c087027d72396ba7e612dc5044ecedcc139d4a26237390fd96a2` |
| Unified campaign | `cefc830e4fd972ffb65cb99d17bae2823fda5c0e24370174eba986f593fc2f9c` | `adcd4eff891093369beb50998cc76e37981322e9710059408cddc9df6bfbcd8b` |
| Fixed concentrated pool | `cd2f93718e45286de8cd681f90ab0ab9be0836b7798bbaf5cb378ae253642480` | `4e62552f64c35da61e381627ec8fcd397e2c059c785025ccf0d7409ad04d8a30` |

### Wallet-funded transcripts and funded genesis

The wallet transcript Recipe takes the existing signed operation order and
links each posting to the next. The final posting supplies the pool
successor, the receipt requires that successor, and each wallet requires
the receipt. A delegated payment sits between the two swaps. A credit
forfeiture follows the swap that earned that credit. The two-pool wallet
settlement binds each payout to the receipt for its own pool.

Atomic funded genesis uses the same physical slot binding. The Position
requires the new pool state, and the wallet refunds require the funded
Position. The existing comparison checks the principal, refunds and tick
leaves against separate pool creation and first-range provision.

On CellScript `2055a930f4f04c629f09c78faed5c32e8a9104b1`, the split and
unified liquidity lanes, four-wallet batch, funded genesis, delegated
payment and credit forfeiture matched the fixture at
`7dff15783da85e7d642bf5ae498538161875013d`. Each mode reproduced
198 signed commitments and eight dry-run rejections, including the
observed input Cells, fees and deployed ELFs. The four-wallet lane
also reproduced the original one-command preflight. Its eight-command
settlement used 9,005,174 cycles, 8,971 signed bytes and 4,662 witness
bytes under the existing ceilings of 16,000,000 cycles, 14,336 signed
bytes and 10,240 witness bytes.

The six paired checkers replayed 33 frozen Developer bundles and
independently verified 41 Architect ELF instances. The delegated payment
and credit forfeiture checkers reconciled both wallet balances and the
pool reserves against the signed Cells. The funded-genesis checker
reconciled the initial Position and both asset refunds against the
sequential fixture.

[Wallet Recipe](../examples/ckb-sdk-builder/examples/finance_node/concentrated_wallet_recipe.rs) · [Command boundary evidence](reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#signed-command-boundaries-and-competing-nonces)

## Claim-funded concentrated swaps

Each exchange requires a Claim redemption, a concentrated pool swap and
an output-only swap receipt. Recipe binds the payout and residual Claim
to the redemption, the pool successor and reserves to the swap, and
the receipt to its own Type group. The receipt reads the named payout
and pool successor.

The witness builder gets each swap's actual input and output coordinates
from the Recipe layout. The existing range encoder places the receipt
witness and the trailing tick proof using those coordinates. The shared
builder combines that vector with the Claim entry witnesses. The fixture
compares the signed bytes with the original positional builder, and its
paired replay recomputes Claim balances, pool reserves and authenticated
tick crossings from the committed transaction.
[Reproduction and paired oracle](../examples/ckb-sdk-builder/README.md#atomic-claim-funded-concentrated-swaps)

Developer and Architect ran the same fixture at CellScript
`074169a480ae8f21aa346ccda32631204d57ba35` on CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` with CKB SDK v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The committed transaction
matched the signed bytes from `c112f9ebc7fb3e76db331c733b758427bf68dd93`
in both modes. Its 11,931 signed bytes, 5,183 witness bytes and
9,358,405 tx-pool cycles stayed within the existing ceilings of 12,288
bytes, 8,192 witness bytes and 12,000,000 cycles.

The hash of the signed transaction was
`0xb2e9ac474649f009b5c349af08141ff04fc0f9808b69c970aeb4e2359f396532`.
Paired assurance replayed 11 Developer bundles from frozen source and
verified 8 Architect ELFs.

Each Claim spent 58 units to receive 52 units, leaving 542 units in
the residual Claim and its vault. The two trades crossed ticks 4036
and 4156. The same commit reproduced all 17 signed transactions in the
five previously migrated paths using the shared builder. Their paired
checks also passed the independent accounting and artifact replays.

The Work Order integration also reran `concentrated-claim-batch`
on CellScript `d2ba7d57735e3e98df7ed321654951b2678f2e6d`. Each
mode reproduced all 18 signed commitments from the earlier run. The
paired checker reconciled the signed ledger, replayed 11 frozen
Developer bundles and verified eight Architect ELFs. The Recipe
settlement used 9,358,405 cycles, 11,931 transaction bytes
and 5,183 witness bytes. The node report SHA-256 digests were
`357626555ae54d28748eefd85a9fe69564b96452d72294b8fb1d8c7c1fc761cf`
for Developer and
`3eb9da7938fe09d84650dfc55ac43a32932c2285cecb2e2310e85118d2342800`
for Architect.

## Ordered multi-pool settlement

The ordered fixture gives each command an Action with named
intermediate results. Wallet credits live in the signed transcript and
can become a later command's input. The SDK derives wallet movements
from the quoted ledger and allocates each debit against the opening
balance and then available credits in posting order. Successive
writers to the same pool, Claim or Position also depend on one
another. The Recipe uses the resulting Action order to place the
existing transcript rows and their matching proof slices.

The wallet, Claim and Position variants use the same Recipe builder.
In the Claim fixture, a 21-unit B payment takes 20 units from the
preceding swap and one unit from the partial Claim redemption. The
payment funds the next pool's swap. The payer closes with one unit of
B, and the residual Claim retains eight units of backing.
The Position fixture also rebuilds its quote after a competing
transaction replaces the live pool Cells.

Both assurance modes ran each variant with both receipt architectures
from CellScript commit `5126290ceceb6cf45e8831802c48a30b11c26a30` on
CKB 0.207.0 at `f7fa4436737756f97a24e254f22c13a36316ecea` and CKB
SDK Rust v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
Each signed settlement matched the corresponding earlier transaction
byte for byte. The input Cells, witness sizes and cycle counts also
matched. The Position run reproduced the rebuilt transaction and the
retired draft.

The paired checker decoded the signed Cells and reconciled the wallet,
pool, Claim and Position postings across both assurance modes and both
receipt architectures. It independently checked the Claim funding
dependencies in the Recipe report, replayed 62 Developer bundles from
frozen sources and verified 46 Architect ELF instances.

| Settlement | Signed bytes | Witness bytes | Partitioned cycles | Complete-replay cycles |
| --- | ---: | ---: | ---: | ---: |
| Wallet | 11,924 | 5,062 | 10,883,653 | 12,047,409 |
| Claim | 13,963 | 5,310 | 14,236,588 | 15,446,257 |
| Position | 18,121 | 8,624 | 17,065,443 | 19,827,878 |
| Fixture ceiling | 20,480 | 13,312 | 28,000,000 | 28,000,000 |

[Reproduction and architecture comparison](../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

### Wallet-signed constant-product routes

Each quoted path is a Recipe Action with one child per pool. A hop
requires the preceding hop's proceeds, and the wallet Action requires
the terminal result of each path. Each pool Lock selects its state
predecessor and binds two reserve successors. Intermediate assets move
between pool reserves. The wallet supplies the two endpoint asset Cells
and one capacity Cell.

The existing quote and witness encoders use the planned coordinates.
The builder compares unsigned and signed transactions with the
positional reference. The same projection builds submitted routes, the
signed single-path preflights evaluated against competing splits, and
the unsigned draft retired after a competing pool spend. The route
across fixed fee tiers uses this builder with the fees from the
continuing pool states.
[Atomic split route reproduction](../examples/ckb-sdk-builder/README.md#atomic-split-routes)

The pinned-node campaign used CellScript
`1ab8e1a2db9fad55d750e4e99b4f5d1309699a06`, CKB
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The split route baseline
used CellScript `be15764a0548968598783a70db33fe58211d995c`.
The fee-tier baseline used
`1b2fff39ccc2514511760f322aeb0ead6666e8ff`.

| Fixture | Signed commitments per mode | Recipe settlements per mode | Signed Recipe preflights | Peak Recipe settlement cycles | Peak signed bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Atomic split routes | 27 | 8 | 2 | 7,567,115 | 7,084 | 913 |
| Fixed fee tiers | 23 | 1 | 0 | 4,423,347 | 4,164 | 517 |

Both single-path alternatives stayed off chain. They used 4,423,946
and 4,446,653 cycles, with 4,168 signed bytes and 521 witness bytes
each. The fee-tier route used the pools at 0 and 30 basis points and
left the 1,000-basis-point predecessor live.

Each mode reproduced the baseline signed bytes, input Cells, ELF
hashes and recorded cycles. The competing settlement kept its signed
bytes and added a measurement of 3,046,295 cycles in both modes. The
retired draft kept its baseline hash, and the rebuilt transaction
spent the observed replacement. Wallet balances and pool reserves were
reconstructed from the signed history using
`check-finance-solvency`. The checker recomputed each floor-priced
output and ceil-priced input from the signed reserve transitions. Each
lane replayed 16 frozen Developer bundles and independently verified
seven Architect ELFs. The split-route count includes both signed
preflight bundles.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Atomic split routes | `d5fc1724b756b1e1b97ced471edfc66c984f3c842cd81370889a895a20553265` | `46aff7cf3efdfba4940f24c146328f801d37c18e2ef3a7cdd5517df62e281316` |
| Fixed fee tiers | `cf1745368441f5d3af20ef59c902f034873aa62abe11115b60a43d6aa08b922e` | `3343a27d9a5f7a4a5422d6526d52a2dedbbfbc9b2614ff63ad8e7829e648fc7f` |

### Mixed constant-product and concentrated routes

Each path binds the constant-product Lock, the concentrated pool Type,
and the output-only swap receipt Type. A forward path makes the first
pool's proceeds a required result for the second leg. Reversing the
route reverses that dependency. The Recipe keeps the existing transaction
layout for both directions. The concentrated leg draws its gross input
from a dedicated wallet Cell, and each path in a split route binds a
distinct payment. The receipt follows the concentrated pool successor,
and the final wallet settlement requires every path.

The quote and tick proof determine amounts and outputs. Their existing
encoders take the pool coordinates from the Recipe plan. The builder
compares unsigned and signed bytes with the original positional
construction before submission through the existing recovery journal.
On a competing fill, the generated fixture retires the unsigned draft
and builds the second holder's Recipe from the confirmed pool
replacements.
[Mixed route Recipe](../examples/ckb-sdk-builder/examples/finance_node/mixed_route_recipe.rs) · [Fixed route reproduction](../examples/ckb-sdk-builder/README.md#mixed-constant-product-and-concentrated-routes) · [Generated campaign](../examples/ckb-sdk-builder/README.md#replay-a-generated-two-hop-route-campaign)

The pinned-node campaign built CellScript
`1b2fff39ccc2514511760f322aeb0ead6666e8ff`, with CKB at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The signed baseline used
CellScript `be15764a0548968598783a70db33fe58211d995c`. The fixed routes
exercise forward and reverse trades in both exact amount modes. The
split fixture includes a trade outside the capacity of any individual
path. The generated campaigns use seed 8231 and two wallet holders.
Each mode reproduced all 118 signed commitments, the observed input
Cells, node cycle counts and deployed ELF hashes. The retired unsigned
draft had the same raw transaction hash and the same pool predecessors
as its baseline in each receipt design.

| Route fixture | Signed commitments per mode | Recipe transactions per mode | Peak cycles | Peak signed bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Single path, split receipt | 14 | 4 | 4,068,934 | 6,601 | 1,627 |
| Single path, unified receipt | 14 | 4 | 4,114,263 | 6,601 | 1,627 |
| Two paths, split receipt | 20 | 5 | 7,177,715 | 12,663 | 3,237 |
| Two paths, unified receipt | 20 | 5 | 7,185,764 | 12,663 | 3,237 |
| Generated campaign, split receipt | 25 | 8 | 7,158,837 | 12,663 | 3,237 |
| Generated campaign, unified receipt | 25 | 8 | 7,183,003 | 12,663 | 3,237 |

The single-path limits are 12,000,000 cycles, 12,288 signed bytes and
4,096 witness bytes. Two-path settlements use 22,000,000 cycles, 24,576
signed bytes and 8,192 witness bytes. The fixed fixtures also exercise
missing intermediate funding and insufficient distinct payment Cells
before signing.

The fixed route checks matched authenticated settlements across the
two receipt designs for all nine cases. They replayed 18 frozen
Developer bundles and verified 46 Architect ELF instances. The
independent campaign ledger decoded the signed inputs and outputs
for all eight settlements in each receipt design. It reconciled both
holders and all four pools, including the settlement rebuilt after
the competing fill. It replayed 17 frozen Developer bundles for each
design and verified 12 Architect ELFs for split receipts and 11 for
unified receipts. The cross-design comparison matched the two holders'
balances and the four pool trajectories. Its SHA-256 digest was
`b552948c19a7d0daccc23416e9f4d2a4282266d0ce7361ebf803ff3df3c77be1`.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Single path, split receipt | `337b8900d1c7887803f85694432f20bc66333f00265b5cac38df043095624960` | `52be2d80512014bd093f224dd4f99c8f59fa1e222b4f7f37db40ed02956a1f30` |
| Single path, unified receipt | `6943d70f8926470f7b5517308de46dfdda2d4cc996153b77da983ba77f1928c0` | `2a37f333a7c7bc83127353fd56cfe93ea39701e6d5f1fd82ab85e01d60f0fa5d` |
| Two paths, split receipt | `2dceceb2ef4f1c8411d7facf6f8a624efb328045c640aacf1916a7143635b941` | `bbb7b6d219b0fd2eced76fa42d58de39de7c3693eb4aa55f4c95c7af2406e2b2` |
| Two paths, unified receipt | `f2facf62fdf9c266f8546a642a50d7100f221c84cf65b88bec893f2b052a1e88` | `ebe9e74ed464d359b5ef4d9d740c549d7c852dd54c9b0c2ab038358ddaed9a04` |
| Generated campaign, split receipt | `808794bcc522f1a89b6a04244352bb6dcc661d798d3dc4817ad95c865c0403fd` | `7bb2c78611ec984084f4519fef445f2d3fe1b7d31fc450a155698dddc2453485` |
| Generated campaign, unified receipt | `9d87da1a4c49658a0f461e0be2a46684213664378e38bd74fc10dc8b20a182ad` | `de360b6392ae88322e5a6f195607ab4e64a0f68f9af7f1ce7c046b32b2529c71` |

### Funded routes with shared Hooks

The funded route Recipe names the trader's deposited asset, the
capacity Cell, and the route descriptor. Settlement binds each pool's
Lock to its predecessor. The second pool requires the first pool's
proceeds, and the route Lock handles the input remainder and output
asset together. A release Recipe returns the settled assets or the
funded balance from an unfilled route.

Both Hook deliveries bind the manager's change and both pool
successors. Exact-child delivery projects the approval as a required
result and uses the existing ordered callback CellDep. Receipt delivery
also projects the callback's Type group at the approval output. The
route Recipe uses the planned coordinates for both pool witnesses and
the route entry. In the existing C4 fixture it binds the selected
trailing Cell permutation and its whole-Cell refunds.
[Funded route Recipe](../examples/ckb-sdk-builder/examples/finance_node/funded_route_recipe.rs) · [Two-pool Hook reproduction](../examples/ckb-sdk-builder/README.md#one-manager-across-two-pools)

The paired node runs used CellScript
`c8756504f93ee7c4be76ad2e9813c399319852ef`, CKB
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The three specialized
lanes used CellScript `1b2fff39ccc2514511760f322aeb0ead6666e8ff` as
their baseline. The C4 baseline used
`1ab8e1a2db9fad55d750e4e99b4f5d1309699a06`.

| Fixture | Signed commitments per mode | Funded route Recipes | Peak routed swap cycles | Peak signed bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Plain route | 23 | 6 | 5,774,462 | 4,890 | 589 |
| Exact-child Hook | 18 | 8 | 7,943,210 | 5,205 | 674 |
| Receipt Type Hook | 18 | 8 | 7,973,567 | 5,455 | 690 |
| Complete C4 fixture | 60 | 6 | 7,801,946 | 5,408 | 690 |

Both modes reproduced 119 signed commitments, including 28 funded
route Recipes. Signed bytes, observed input Cells, resource use and
deployed ELF hashes matched their corresponding baselines. The C4
pair also reproduced the selected trailing permutations and their
whole-Cell refunds.

The paired replay used CellScript `228cfcf130601b060fecae55bb4c4e9f0400a833` for
the host checker. Rebuilding the compiler and the finance example at
that revision produced the exact tested binaries. The checker treats
RPC send duration as a measurement of each run.

The independent checker reconciled all 59 commitments in the three
specialized lanes. It replayed 26 frozen Developer bundles and verified
23 Architect ELF instances. The Hook comparison matched the signed
reserve and wallet movements for both amount modes across both delivery
forms. The existing reserve-growth cap scenario returned the full
deposit through the release Recipe.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Plain route | `7bc702e9784a3c795cba2a8b768fd4995dfeaa6191eafbac6b4efe7269b07097` | `e386eeefb289521bf25cf2ccacce7a328b0ff21f667a1e9f6abcab1b32e9cc16` |
| Exact-child Hook | `76aa1584ee93f13f84c42c3d66a20e87ea1ed4195c2ccb256332f800abfb18a2` | `63258c1ed72ceaa8a120ece6e6ffccb29650bb854a16e8b839e2b8f2b528dad3` |
| Receipt Type Hook | `394db5660f25062e9561590798ae46c98264c9d5d0f201abee74cbd3e0b1751a` | `4cf2046b93215586585ec18fb2a823e42a43e9d165e165cdf7993a16b36958d2` |
| Complete C4 fixture | `14fc75be964d1b9941b6355e1f44eab2d136f45bdbf764b508e8505532de7597` | `b37e8a54032a46aa151ba8f22496bf0b9f353527b59848cf0b3438ad5c55bfbb` |

## Order settlement and shared maker payments

The direct settlement Recipe binds the pool and order transitions to
the funded taker. The order requires the pool's proceeds as its maker
payment. The taker's settlement requires that payment and the continuing
pool state. The funding and release Recipes bind the original deposit
and the returned asset.

For two orders, the allocation Recipe binds each order to the maker
outputs named by its signed credit rows. Several orders may require
the same payment output. The buyer's outputs require the completed
allocation, and the witness encoders use the planned order and buyer
coordinates. The transaction includes each physical maker payment once.
Trailing Cells in the 32-input fixture retain their original whole-Cell
refunds. A stale plan releases all four original custody Cells.
[Order composition Recipe](../examples/ckb-sdk-builder/examples/finance_node/order_composition_recipe.rs) · [Pinned-node fixtures](../examples/ckb-sdk-builder/README.md#disposable-financial-node-example)

The paired runs used CellScript
`791bec9f63cdf76c15381a3670f1bf68f623a35f`, CKB
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Both baselines used
CellScript `c8756504f93ee7c4be76ad2e9813c399319852ef`.

The direct swap used 50 A to produce the 248 B paid to the maker.
The order delivered 100 A, bringing the taker's released balance
from 200 to 250 A. The allocation credited 5 and 7 units to the two
orders. The two-row case delivered a single payment of 12. The
four-row case delivered two payments of 6 at 32 inputs and 32 outputs.

| Settlement | Complete cycles | Complete signed bytes | Complete witness bytes | C4 cycles | C4 signed bytes | C4 witness bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Direct pool and order | 5,216,016 | 4,558 | 557 | 7,209,211 | 5,013 | 658 |
| Two credit rows | 4,787,594 | 3,961 | 517 | 4,782,740 | 3,961 | 517 |
| Four credit rows | 5,557,601 | 8,242 | 885 | 7,196,405 | 8,876 | 954 |

Developer and Architect each reproduced all 57 commitments in
`complete` and all 60 in `complete-c4`. Each lane contains nine
new order-composition Recipes. Both modes matched their baseline signed
bytes, observed input Cells, node cycles and deployed ELF hashes.

The paired solvency checker rebuilt the signed history in each lane.
It independently recomputed the pool quote, cumulative order
entitlements, the sum of the credit rows for each physical payment,
and both deposits and releases. Each lane replayed 31 frozen
Developer bundles and verified ten Architect ELF instances.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Complete | `9d88361104c6d226c8eb7373d9b340fa87f60ef60874d3ee451be00559aeba5a` | `318e92b9f8d188204f06e0eece8989ad60ff2c2631fa17e08b53c01779bfbe11` |
| Complete C4 | `7ec2f63a89c80da82581e08b7b02671ea1a4cb99dad72af1186ba7e9af238d67` | `1970093a1d01d02aae5e2d51dd0260289fbf004055b82498a778f1cc5cff5e51` |

## Lifecycle Hooks and inventory accounting

The lifecycle Recipe connects the before phase to the pool transition,
the pool result to the after phase, and both phases to the Hook State
successor. It binds the pool Lock, Hook State Type and carried state's
Lock to their named Cells. The exact-child and receipt routes use the
same Recipe with their respective compiled entries.

The inventory Recipe binds the book, reserves, wallets and fee vaults
to named ports. A swap consumes the before-swap adjustment and exposes
the booked successor to the after-swap phase. A liquidity adjustment
selects the post-add or post-remove phase. Receipt delivery publishes
the quote in an additional typed output. The SDK places the existing
entry witness at the book, wallet and authority ports. The bound change
port keeps its position when a receipt follows it.

The pinned-node campaign used CellScript commit
`4bc464c192e961e1f58ae700cc6a62186e0ec285`, CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust v5.1.0
at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The baseline is
CellScript commit `5126290ceceb6cf45e8831802c48a30b11c26a30`.
Both Developer and Architect matched the baseline across all 77
committed transactions, including the 37 assembled by Recipe.
The comparison covered the signed transaction bytes, input Cells,
deployed ELF hashes, capacity accounting and node cycles.

The paired checker reconciled all eight Hook transitions across both
routes. The pool closed with reserves of 111,995 A and 540,128 B after
eight Hook state updates. The inventory checker reconstructed each
return and reconciled the same book, wallet and vault postings across
the direct, exact-child and receipt routes. The campaign replayed 43
Developer bundles from frozen sources and independently verified 29
Architect ELF instances.

| Lane | Recipe transactions | Maximum cycles | Maximum signed bytes | Maximum witness bytes | Ceilings in the same order |
| --- | ---: | ---: | ---: | ---: | --- |
| Hook lifecycle, exact child | 8 | 3,587,727 | 3,624 | 373 | 10,000,000 / 8,192 / 1,024 |
| Hook lifecycle, receipt | 8 | 3,320,669 | 3,550 | 373 | 10,000,000 / 8,192 / 1,024 |
| Inventory returns, all three routes | 21 | 3,892,968 | 4,981 | 678 | 5,000,000 / 8,192 / 1,024 |

[Hook lifecycle commands](../examples/ckb-sdk-builder/README.md#check-only-pool-lifecycle-hooks) · [Inventory return commands](../examples/ckb-sdk-builder/README.md#inventory-return-delta-permissions)

### Governed native fees and treasury settlement

The native fee Recipes cover pool opening, rate updates, swaps, protocol
fee collection, and extension treasury funding and withdrawal. The swap
Recipe binds the selected rate, pool transition, fee policy successor,
protocol vaults, and wallet proceeds. Extension swaps also bind the
extension state, its vaults, and the actor Cell. The existing quote and
witness encoders produce the fee split and adjustment transcript.

The independent checker reads the old rate state and signed gross input,
recomputes constant-product pricing and the protocol share, then
reconciles both vault balances, the trader's debits and credits, and the
transaction fee. It also checks that collection and extension management
transfer the full signed amounts between wallet and vault. The existing
live-Claim replay verifies the same before and after vault OutPoints.
[Native fee Recipes](../examples/ckb-sdk-builder/examples/finance_node/fee_treasury/recipe.rs) · [Signed fee ledger](../crates/cellscript-tools/src/finance_assurance/native_fee_recipe.rs)

The `fee-treasury` and `fee-extension` pairs ran application commit
`e7c75e4add1c0c5c34aea7488676d901243ff05a` with the pinned CKB and SDK
above. Each assurance mode matched all 62 signed commitments against
the baseline at `d2531a1b9`, including resolved inputs, measured cycles,
witness bytes, and ELF inventories. The two lanes account for 34 newly
composed commitments per mode.

| Lane | New Recipe commitments per mode | Peak cycles | Peak transaction bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: |
| `fee-treasury` | 16 | 3,480,205 | 4,274 | 425 |
| `fee-extension` | 18 | 5,398,507 | 5,283 | 582 |

The fixtures retain their cycle ceilings of 5,000,000 for treasury
operations and 6,000,000 for extension operations, with limits of 8,192
transaction bytes and 1,024 witness bytes. The child and Type routes
produced the same settled balances within each lane. Protocol collection paid 5,423,171 shannons and 45 token base units.
The extension withdrew 100,000 shannons and 12 token base units, leaving
the separate protocol claim at 5,422,606 shannons and 45 token base units.
[Protocol fees fixture](../examples/ckb-sdk-builder/README.md#governed-protocol-fees-on-the-pinned-node) · [Extension fixture](../examples/ckb-sdk-builder/README.md#extension-charges-and-rebates-on-the-pinned-node)

### Concentrated fee policy and extension settlement

The governed range Recipes bind policy creation and revisions, pool
creation, and each swap to their existing Type entries. A swap carries
the quoted policy CellDep into the ProtocolBundle. Its receipt requires
the pool successor and, when the swap spends a separate fee vault, the
vault successor. The payout and residual assets depend on that receipt.

The same composition handles collection from the pool or independent
custody. A wallet collection uses one output slot per asset. A Claim
collection continues the backing vault and mints a ticket for each asset
with a positive payment. Claim redemption continues the vault and pays
the underlying asset alongside the residual ticket or its storage refund.
The extension vault uses its own transition for prefunding and withdrawal.

Both extension pair Recipes require the first leg before the second.
The mixed pair binds the Claim debit to its selected leg, and the paired
checker reads that order from the signed receipt. The Type and exact-child
deployments use the same composition for the generated campaign.

The Developer and Architect runs used CellScript
`7dff15783da85e7d642bf5ae498538161875013d` and compared against the fixture
at `e7c75e4add1c0c5c34aea7488676d901243ff05a` with CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust v5.1.0 at
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Each mode matched the earlier
builder's 298 signed commitments and 99 dry-run rejections across 15
lanes, including the input Cells, fees and deployed ELFs. The concentrated
fee Recipes constructed 192 commitments per mode. The comparison
includes both custody designs, both extension deployments and the
generated campaign at seed 8231. Seed 4410178 added 58 commitments and
six dry-run rejections per mode across the two extension deployments.
These also matched the earlier builder. The paired checkers reconcile
the signed fee and campaign ledgers and verify Recipe slots and entries
against the admitted ProtocolBundles.

Across these runs and the two native fee lanes, 19 pairs replayed 332
frozen Developer bundles and independently verified 181 Architect ELF
instances. The custody checker reconciled 12 wallet-payout checkpoints and
20 Claim-payout checkpoints across the in-pool and independent vault
designs. The generated campaign matched the leg order, wallet and Claim
liabilities, and extension balances in both deployments at each seed.

| Recipe operation | Peak pool cycles | Peak signed bytes | Peak witness bytes | Fixture ceilings in the same order |
| --- | ---: | ---: | ---: | --- |
| Governed pool creation | 2,054,053 | 4,070 | 301 | 5,000,000 / 4,096 / 512 |
| Governed swap | 5,809,071 | 8,041 | 2,766 | 6,000,000 / 8,192 / 4,096 |
| Protocol fee collection | 3,054,103 | 4,794 | 445 | 6,000,000 / 8,192 / 4,096 |
| Two-wallet extension pair | 8,204,530 | 9,831 | 4,991 | 12,000,000 / 12,288 / 8,192 |
| Mixed wallet and Claim pair | 8,796,490 | 10,958 | 5,159 | 12,000,000 / 12,288 / 8,192 |

| Comparison report | SHA-256 |
| --- | --- |
| Wallet payout custody | `e99c554dfce92491d3b3769b2f213d1528217ab0a3842d4b76fd5e80571d19fe` |
| Claim payout custody | `4010abc74b61ee29015a6a39c43c77c25f30bd9cf2c67abae12dab03250303e4` |
| Extension campaign, seed 8231 | `41de74239bb451a71e8d5c6ab358103995139d4299f3e76de2c46a5ff095b412` |
| Extension campaign, seed 4410178 | `b45ac0a32d8d6625dec17e02e28caa4c57bcfa9291cd3197616b349b0c16aed4` |

[Range fee Recipe](../examples/ckb-sdk-builder/examples/finance_node/concentrated_fee_recipe.rs) · [Paired custody commands](../examples/ckb-sdk-builder/README.md#governed-concentrated-fees) · [Extension campaign commands](../examples/ckb-sdk-builder/README.md#replay-a-generated-mixed-extension-campaign)

## Signed Intent settlement

The swap Recipe binds the pool and reserve Cells to the pool entry and
the mandate and custody Cells to the Intent entry. The pool successor
provides the payout, and the payout is required by the nonce successor.
The Claim Recipe binds the vault and ticket to their separate Type
groups. It connects the redemption payout to a nonce successor whose
output sits after the residual ticket or capacity return.

Both layouts feed the existing witness bytes and genesis HeaderDep
into the common Recipe builder. They compare the materialized
transaction against the domain builder before and after signing. The
same layout applies to registered settlement, detached settlement,
and rebuilding against a confirmed replacement pool or vault.

The pinned-node campaign used CellScript commit
`84b9ef2a17c6c50055c0b65df7ae2e859094c24f`, CKB 0.207.0 at
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust v5.1.0
at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. The comparison
baseline is CellScript commit `4bc464c192e961e1f58ae700cc6a62186e0ec285`.
Developer and Architect reproduced all 26 signed commitments across
the two lanes, including the five Recipe settlements. The deployed
ELFs, preflight cycles and observed input Cells matched the baseline.
Each run derived its non-genesis HeaderDep controls from its own chain
and checked the expected rejection.

The paired checker recomputed the swap payouts from the signed
reserves, followed the Claim vault and mandate predecessors and
reconciled the final ticket-capacity refund. It completed eight
Developer frozen-source replays and independently checked 13
Architect ELF instances. The shared wallet-deadline flow passed
another four replays and 11 ELF checks.

| Intent settlement | Payout | Cycles | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: |
| Swap, detached after repricing | 9,741 B | 7,796,422 | 3,400 | 413 |
| Swap, registered | 9,367 B | 4,153,696 | 3,400 | 413 |
| Claim, detached after vault replacement | 2,500 | 6,745,865 | 2,709 | 305 |
| Claim, registered | 2,500 | 3,087,623 | 2,709 | 305 |
| Claim, final redemption | 3,000 | 6,734,462 | 2,608 | 305 |

The fixtures enforce 10,000,000 cycles, 8,192 serialized transaction
bytes and 1,024 witness bytes. The Claim vault finishes with 3,500
units of backing for the remaining independent ticket. The owner
recovers the full capacity of the exhausted mandate ticket.

[Swap replay](../examples/ckb-sdk-builder/README.md#signed-swap-intents) · [Claim replay](../examples/ckb-sdk-builder/README.md#delegated-typed-asset-claim-redemption)

### Batch, native Claim and Position Intents

Each leg of a two-mandate batch uses the single-swap Recipe and binds
its own pool, payout and nonce successor. The batch requires both legs
and has one shared fee input. The native Claim uses the redemption
Recipe with a payment-storage input. Its payout draws spendable
capacity from the vault and occupied capacity from that input.

Position collection ties both fee outputs to the Position successor and
marks the mandate pending. A subsequent Recipe consumes the exact fee
Cells and clears the pending state while paying the beneficiary. A
zero amount keeps the existing untyped Cell in that slot. Both steps
project to the existing ProtocolBundle groups.

All five Signed Intent lanes ran from CellScript commit
`acf167da72616ac910eb1d1edeb2c11585bb9b9b` using the same CKB and
SDK pins listed above. The three added lanes used the pre-Recipe
baseline at `4bc464c192e961e1f58ae700cc6a62186e0ec285`. The negative
native Claim header controls each used a non-genesis header from the
chain on which they ran.

Developer and Architect reproduced all 83 signed commitments across
the five lanes, including 14 Recipe transactions. The deployed ELFs,
input Cells and node cycle measurements matched the baselines. Each
node report retains its setup tip and local timings.

The independent ledger calculated both swaps in each batch and
reconciled residual refunds of 2,000 and 2,400. The native Claim paid
80 CKB of spendable capacity to the recipient and settled the remaining
vault through the independent holder's redemption. The Position
releases paid 63 A and 33 B, followed by 11 A and zero B. The five
paired runs completed 17 Developer frozen-source replays and standalone
verification of 32 Architect ELF instances.

| Recipe path | Committed settlements | Maximum cycles | Maximum signed bytes | Maximum witness bytes | Fixture ceilings in the same order |
| --- | ---: | ---: | ---: | ---: | --- |
| Two-mandate batch | 2 | 14,144,334 | 6,084 | 741 | 16,000,000 / 8,192 / 1,024 |
| Native Claim redemption | 3 | 6,639,640 | 2,266 | 289 | 10,000,000 / 8,192 / 1,024 |
| Position fee collection | 2 | 7,260,441 | 5,084 | 1,367 | 10,000,000 / 8,192 / 2,048 |
| Position fee release | 2 | 2,756,891 | 2,030 | 217 | 10,000,000 / 8,192 / 1,024 |

[Two-mandate replay](../examples/ckb-sdk-builder/README.md#two-mandate-swap-batches) · [Native Claim replay](../examples/ckb-sdk-builder/README.md#delegated-native-ckb-claim-redemption) · [Position replay](../examples/ckb-sdk-builder/README.md#delegated-concentrated-position-fees)

## Position migration through Recipe

A migration requires two Position transitions. The withdrawal produces
principal for either an explicit skip or a rebalance. The import consumes
that result and produces the destination funding transition. The final
refund depends on the import. A split swap receipt binds the rebalance
and the funding receipt binds the rebalance and import. A unified
receipt binds both results in one Cell.

The Recipe lays out each pool, its reserves and its Position as one
leg. The SDK encodes pool and receipt witness coordinates from the
named roles. The existing quote supplies the funding proofs and the
selected swap tape. The SDK assembles the same command independently
with the positional builder and compares both unsigned and signed bytes.
When a competing donation replaces the destination pool and reserves,
the rebuilt candidate keeps the source, Position inputs and command
bytes. The owner signs the new transaction.

The fixed-node matrix used CellScript commit
`d26af47615c82f8c67798ad8edcd0299b337b384` and the CKB and SDK pins listed
above. The three fixed paths used the baseline at
`84b9ef2a17c6c50055c0b65df7ae2e859094c24f`. The four generated
campaigns used seed `8231` and the baseline at
`acf167da72616ac910eb1d1edeb2c11585bb9b9b`.
Each assurance mode reproduced all 136 signed commitments, including
22 Recipe migrations. Input Cells, deployed ELF hashes and cycle
measurements matched the corresponding baselines.

Independent accounting reconciled the three fixed paths from signed
Cells and checked the four generated campaigns against the reference
ledger. The split and unified receipts agreed on outcomes for both
single-entry and tagged dispatch. The single-entry and tagged-dispatch
runs also agreed on outcomes within each receipt design. The seven
paired runs completed 66 Developer frozen-source replays and standalone
verification of 67 Architect ELF instances.

| Migration path | Recipe transactions | Maximum cycles | Maximum signed bytes | Maximum witness bytes |
| --- | ---: | ---: | ---: | ---: |
| Explicit skip | 2 | 4,245,829 | 8,532 | 3,469 |
| Split receipts | 2 | 5,019,523 | 10,810 | 5,063 |
| Unified receipt | 2 | 4,914,807 | 10,423 | 5,019 |
| Split campaign, single entry | 4 | 5,032,454 | 10,810 | 5,063 |
| Split campaign, tagged dispatch | 4 | 5,069,579 | 10,916 | 5,169 |
| Unified campaign, single entry | 4 | 4,907,132 | 10,423 | 5,019 |
| Unified campaign, tagged dispatch | 4 | 4,955,193 | 10,529 | 5,125 |

The skip fixture limits are 6,000,000 cycles, 12,288 transaction
bytes and 4,096 witness bytes. Selected rebalances use 12,000,000
cycles, 16,384 transaction bytes and 8,192 witness bytes.

After the destination donation, the two receipt designs both used
5 A to buy 3 B and funded the destination with 8 A and 7 B. The wallet
received 13 A and 22 B. Full exit withdrew 57 units of each asset,
funded 8 A and 7 B after the reverse trade, and refunded 52 A and 46 B.
The source Position retained its 60 A and 30 B fee claim and its
fractional carry with zero liquidity.

[Pinned migration lanes](../examples/ckb-sdk-builder/README.md#atomic-concentrated-position-migration) · [Generated migration campaign](../examples/ckb-sdk-builder/README.md#replay-a-generated-position-migration-campaign)

### Constant-product LP migration

The prefunded Recipe binds the source LP debit, the two returned
assets, the optional exchange, and the destination deposit. An
explicit skip carries the withdrawal proceeds directly to the
deposit. The destination LP Type selects the minted share output.

The same-pool Recipe expresses withdrawal, optional rebalancing, and
redeposit through one continuing pool group. A target-pool Recipe
binds the source and destination independently and orders the
rebalance before the destination deposit. Both layouts carry the
existing signed migration plan and refund Cells. The paired-policy
variant uses the deployed export and import entries and preserves
the selected policy CellDep in the signed transaction.

The independent checker reconstructs proportional withdrawal,
floor-priced swaps, rounded deposit requirements, share minting,
and refunds from signed Cells. It connects each stale predecessor
observation to the rebuilt transaction that committed.
[Migration Recipe](../examples/ckb-sdk-builder/examples/finance_node/migration_recipe.rs) · [Pinned migration fixtures](../examples/ckb-sdk-builder/README.md#prefunded-atomic-liquidity-migration)

The paired node campaign built CellScript
`0ed4c426b513a509cc408da285956e0d79bae64e`, with CKB
`f7fa4436737756f97a24e254f22c13a36316ecea` and CKB SDK Rust
`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`. Both signed baselines
used CellScript `c8756504f93ee7c4be76ad2e9813c399319852ef`.

| Migration | Recipe settlements per mode | Peak cycles | Peak signed bytes | Peak witness bytes |
| --- | ---: | ---: | ---: | ---: |
| Prefunded | 2 | 6,491,107 | 7,427 | 833 |
| Same pool | 3 | 3,204,227 | 3,080 | 425 |
| Destination pool | 3 | 4,838,702 | 4,844 | 645 |
| Paired pool policies | 2 | 4,938,464 | 4,963 | 653 |

The prefunded limits are 15,000,000 cycles, 12,288 signed bytes and
1,024 witness bytes. The same-pool limits are 9,000,000 cycles,
4,096 signed bytes and 768 witness bytes. Both destination-pool
variants use 14,000,000 cycles, 7,000 signed bytes and 900 witness
bytes.

Each mode reproduced all 43 signed commitments, including ten
migration Recipes. Signed bytes, observed inputs, cycle counts and
deployed ELF hashes matched the baselines. The three stale quotes
were rebuilt and their replacements committed under the original
amount bounds.

The paired ledger used CellScript `d56225779d6cc8a028f52bea5db1ac0348b24de3`
as its host checker. It includes the miner funding used by the
separate pool policy deployment. The rebuilt compiler and finance
example matched the tested binaries byte for byte.

The independent ledger replayed 16 frozen Developer bundles for
liquidity migration and seven for paired pool policies. It verified
seven and nine Architect ELF instances respectively. The reserve,
share, and refund calculations agreed with all ten signed migrations.

| Node report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Liquidity migration | `9b5ba5bd84c4ae40964568a5baa86116d2b7865519914b6580eaf3bed102518d` | `103cbcc6a7f18dff80648a488f712a8dd78f22dd1c38151e35086283b45da661` |
| Paired pool policies | `1c6f52fd287640ec6b503e933c93f7d858c53f9194c68049bcdba1c9c39a7f38` | `82acac92f46ce7800a65e3c6b765b3ed96c71ac2d2d88296ff0e361f0af2b269` |

## Typed output sharing

A Recipe typed result names a producer's output, the schema identity and
the Actions that read it. The planner projects that declaration into an
ordinary closed role on the ProtocolBundle draft. It derives the producer
and reader claims from their selected entries, the shared output position
and the resource type name. Each participant must have one matching claim.
The ProtocolBundle checker admits the schema and records the resolved
participants. A Script entry can anchor to a slot declared by another
Action, so a Lock and Type can both identify one physical input.

The existing three-artifact composition test builds a closed role from
the Recipe, then materializes the resulting transaction. One producer
and two readers share a single output. The test exercises a misplaced
reader claim and a missing reader in the resolved record. This path
uses the existing independent-assurance contract for closed roles.
[Closed-role contract](CELLSCRIPT_PROTOCOL_BUNDLE.md#closed-typed-roles)

## Work Order composition

A Work Order starts with a revision and an unassigned quantity. The
`split-work` Action contains `advance` and the nested `allocate` Action.
The latter contains `summarize` and `assign`. Both `advance` and `assign`
require the same `AssignmentSummary` result from `summarize`. The three
Actions use three executing Type groups. Each reader's Type arguments
select the same producer Script, and each reader loads the summary at
the same transaction output.

The Recipe planner can partition one bounded supply in request order into
consecutive ranges on distinct named output slots. Exact starts agree
with the intervals already determined by the requests. An opaque quantity
returns the affected output roles as unknown. The Work Order example
uses the resolved ranges to construct two assignment Cells for ten units.
Developer assurance checks the physical role claims against its frozen
composition. Architect assurance also checks the closed typed binding
from the exclusive producer to both shared readers. The paired checker
reconstructs the workload from the original and successor signed
transactions and compares the observed live Cells.
[Work Order example](../examples/recipe-work-order/README.md)

The paired run used CellScript `d2ba7d57735e3e98df7ed321654951b2678f2e6d`,
CKB 0.207.0 at `f7fa4436737756f97a24e254f22c13a36316ecea`, and CKB
SDK Rust v5.1.0 at `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`.
Each mode confirmed the same deployed programs, order creation and
signed split. The split changed order 21 from revision zero to one
and assigned all ten units. Both executing readers loaded output 1.
The independent ledger matched the four live Cell records and the
exact producer CellDep. The paired checker replayed one frozen
Developer bundle and verified three Architect ELFs.

| Measurement | CKB-VM and pinned node | Fixture ceiling |
| --- | ---: | ---: |
| Cycles | 1,663,569 | 5,000,000 |
| Signed transaction bytes | 1,564 | 2,048 |
| Witness bytes | 149 | 256 |

Omitting the summary child prevented planning. Contradictory exact
capacity claims produced `PB206`. Starting the second allocation at
three overlapped the first allocation. Setting the unit ceiling to
nine prevented a ten-unit plan. An opaque quantity reported
`assign.team-2` as unknown.

The signed serialization hash was
`0xf985cbcaca9461b46bbd0995cb9d0a0516ee777ec39a6be4039e88a728c981ae`.
The initial node report SHA-256 digests were
`8f1597ef25df9da137085adbd7663afa52b361e6537a1efe1099cb9c76d511d6`
for Developer and
`b5e6c4ca7f0f87a5d5ca284eb2c78400cd34d5d28e1379c7f6952fbaa9a659d2`
for Architect.

The same Work Order pair ran on
`be15764a0548968598783a70db33fe58211d995c`. Both modes reproduced the
signed split and measured 1,663,569 cycles in CKB-VM and on the pinned
node. The paired checker replayed the frozen Developer bundle and
independently verified the three Architect ELFs. The node report
SHA-256 digests were
`6d7dc5b85d9d1f4aac3ace7ca158aa7a18bba1dd62faa3e4872e67ea0d543c05`
for Developer and
`d18714c89a7beb2f0ad13ae002c595844a5661af5334ed86af1de95f757604a9`
for Architect.

The paired Work Order replay on
`7dff15783da85e7d642bf5ae498538161875013d` reproduced the signed hash.
Its ledger checked all ten assigned units, replayed one frozen Developer
bundle and independently verified three Architect ELFs. The node report
SHA-256 digests were
`953c765d7e0eb4e9ec5e85c0fcb8332bc2f46009cdca40fad027f81bb8494717`
for Developer and
`9642a4c25e33573c2ed9a260284ee3995290e4e5a1025100e7a6e6d2c984e636`
for Architect.

The [Authoring v17 run](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873)
committed deployment, creation and split on each of two fresh private
chains. Both modes produced the same 1,564-byte signed split with
serialized transaction hash
`0xbab8ec657b34c282b634aa441d8674c11ad8304bc971343e15fa822aa1e3608b`.
The VM and node estimate agreed at 1,690,386 cycles. The paired check
replayed one frozen Developer bundle and verified three Architect ELFs.
The node report SHA-256 digests were
`a7951c6506a66d4587deb4584d913c8a00cd23dd47c446daeeeb794499bc7520`
for Developer and
`a2312623cabead4cce5d7a6215be2e1ad38edbad0cc220e89dd9de987c099169`
for Architect.

## Acceptance sequence

Start with an existing signed financial composition and the matching
independent oracle. Express its required Actions and resource bindings
through Recipe, then reproduce its signed transaction and actual node
result under both Developer and Architect assurance. Extend the same
projection through the recorded roadmap families.

| Existing roadmap family | Required Recipe comparison |
| --- | --- |
| Ordinary swaps and concentrated liquidity | Exact amounts, pool revisions, range changes, reserve Cells and wallet outputs |
| Claim redemption and composed claim swaps | Ticket debits, released backing, fees where applicable, and residual claims |
| Hooks and custom accounting | Required hook result, exact participant group and agreed accounting against the signed transaction |
| Signed Intents | Existing intent entry, nonce successor and result binding for the selected settlement |
| Multi-user and multi-pool settlement | Reused intermediate proceeds and exact independent wallet, reserve and fee ledgers |
| Position migration | Source and destination state continuity, with the selected rebalance or explicit skip |

Use a non-financial state transition with a required child result from a
separate group to exercise the same projection. Bind the exact producer
and selected output, and qualify the composed transaction in CKB-VM
and on the pinned node. The bounded comparison covers a valid shared
read and split allocation, a missing child, contradictory exact roles,
an overlapping exclusive allocation and a resource ceiling. Exercise
an opaque role separately so the planning result records unknown.

The complete regression follows the existing finance acceptance matrix.
For each migrated fixture, record the Recipe and produced ProtocolBundle,
compare exact Cells and signed bytes for equivalent candidates, reconcile
the independent ledger, and retain the existing two-mode artifact and
resource evidence. The business calculations remain in their existing
domain components throughout the builder migration.
[DeFi acceptance record](reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#defi-acceptance-after-the-recipe-migration)
