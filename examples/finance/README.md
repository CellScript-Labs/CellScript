# Bounded financial protocol packages

These are ordinary author-defined CellScript packages implementing the
[selected financial profile](../../docs/CELLSCRIPT_FINANCE_PROFILE.md). They
have no financial compiler intrinsics, administrative reserve key or implicit
cross-contract calls. They are implementation candidates, not accepted,
audited or publicly deployed financial products.

The [C1 settlement intent](settlement/README.md) and
[two-pool route](route/README.md) packages describe their own executing
compositors and admitted net-flow contracts.

The separate [concentrated-liquidity arithmetic package](concentrated-math/README.md)
defines tick conversion, range funding and single-step quotes for the next
roadmap stage. The [concentrated pool](concentrated-pool/README.md) uses shared
code for permissionless genesis and authenticates each pool's own reserve
inventory in idle-donation transactions.

The [linear inventory library](inventory-curve/README.md) implements discrete
buys and sells with independent exact-input and exact-output quotes, limits
and fee allocation.

The pool's private `SwapResult` gives accepted quotes two `u128` amounts
and gives rejected quotes no payload. The fixed-record return ABI carries
that result between helpers. The output balance check compares both reserves
and the LP supply carried from the prior record.

The pool's exact-input and exact-output quote calls label both reserves in
declaration order. Order and Allocation use the same labels for escrow
helpers: `index`, `order`, `controller`, `asset`, and `amount`. Settlement
labels the Pool and Order peers and their controllers. Route labels the pool
identity, controller and both assets on each leg. Settlement and Route use
distinct named input coordinates for their intent and authorizer. They check
capacity bounds with short-circuit `or` blocks before subtracting. Route's
asset scans return the out-of-range amount immediately, while Settlement sums
the result from its individual asset readers. The order example uses `..`
when binding only the fields needed to check a successor.

The example audit also identified the pool's `read_wallet_asset` and
`read_shares` Boolean-plus-amount results as candidates for the same variant
shape. Pool and order mode numbers encode the published witness contract.
NFT `Listing` and `Offer` states and timelock `ReleaseRequest` and
`EmergencyRelease` states occupy declared receipt fields. A migration of
those state fields would need to specify the accepted tag values and wire
layout for each receipt.

## Freeze and deployment dependencies

Compile `asset`, `reserve`, `lp`, `minimum` and `escrow` first. Materialise a separate copy
of `deployment/src/lib.cell` containing their exact CKB ELF data hashes and the
selected chain/network domain, then lock and freeze `pool` with those ordinary
source-package dependencies and `../finance_math`. The tracked all-zero
deployment inputs fail closed for real asset and custody Scripts. Retain the
materialised source snapshot, `Cell.lock`, compiler/checker identities, ELF,
metadata, lowering/source-map records and actual deployed CellDeps together.
The packages import fixed schemas from [`finance_layouts`](layouts/src/lib.cell).
Use each package's declared name as its dependency key.
The composed Locks read those same named fields from actual input and output
Cells and explicitly check the Script identities committed by each intent.

`finance_deployment` exposes seven `public fn() -> Hash` source inputs:
`asset_code_hash`, `reserve_code_hash`, `lp_code_hash`, `minimum_code_hash`, and
`network_domain`, plus `escrow_code_hash` and `allocation_code_hash` for the
order/allocation packages. Configuration is source input to freezing, not a builder
override after executable identities have been selected. All application code
uses immutable `data2` identities. The pool state uses the built-in Type ID;
there is no application upgrade or LP-mint escape.

The dependency order has no hash cycle. LP Type args commit the pool Type ID and
the final pool **code** hash, rather than its configuration-dependent controller
Lock hash. Pool controller args then commit the complete configuration,
including the resulting complete LP Type identity. Reserve args bind the full
pool, controller and asset Script hashes.

## Data and witness contract

Use the compiler-generated fixed Cell-data encoders and entry-witness encoders.
The table below describes their packed bytes; it is not a second manual codec.
All quantities occupy 16 little-endian bytes (`u128`) and must be at most
`1_000_000_000_000`. Their upper 64 bits therefore must be zero. At most 32
transaction inputs and 32 outputs are inspected.

| Package/resource | Fields and byte offsets | Script args |
| --- | --- | --- |
| `asset/AssetData` | `amount:u128` at 0; plain wallet data is exactly 16 bytes; `CustodyData` additionally admits the 96-byte subject/controller/asset tail (112 total) | Complete issuer Lock hash, exactly 32 bytes |
| `reserve/ReserveData` | `amount:u128` at 0; `pool`, `controller`, `asset` hashes at 16, 48, 80; total 112 | CKB hash of the 96-byte tail |
| `lp/ShareData` | `amount:u128` at 0; `pool`, `pool_code` hashes at 16, 48; total 80 | CKB hash of the 64-byte tail |
| `pool/PoolState` | `pool`, `asset_a`, `asset_b`, `lp`, `minimum_lock`, `network` hashes at 0,32,64,96,128,160; `fee:u64` at 192; `nonce:u64` at 200; `reserve_a`, `reserve_b`, `total_lp:u128` at 208,224,240; `revision:u64` at 256; total 264 | CKB hash of the first 208 bytes |

`asset` and `lp` expose ordinary `action verify()` entries. `reserve` and
`minimum` expose `lock verify()` entries. They have no payload parameters;
their generated empty entry payload is still placed using the normal
WitnessArgs ABI. `minimum` always rejects a spend, including destruction and
attempted capacity recovery.

The pool exposes this ordinary Lock entry:

```cell
verify(
    mode: u64, input_base: u64, output_base: u64,
    a_max: u128, b_max: u128, shares: u128,
    min_a: u128, min_b: u128, owner: Hash,
) -> bool
```

All parameters are witnesses encoded by the generated ABI. `owner` is the full
Lock Script hash of the authenticated funding and user asset/LP inputs, not a
pool administrator. Any owner with the admitted assets may operate the pool.

| Mode | Meaning of quantity parameters |
| --- | --- |
| 0, initialise | `a_max`, `b_max` are initial reserves; `shares` is minimum provider LP; `min_a=min_b=0` |
| 1, A→B | Input is `a_max>0`; output must meet `min_b`; `b_max=shares=min_a=0` |
| 2, B→A | Input is `b_max>0`; output must meet `min_a`; `a_max=shares=min_b=0` |
| 3, deposit | `a_max`, `b_max` are deposit maxima; `shares` is minimum LP received; `min_a=min_b=0` |
| 4, withdraw | `shares>0` is authentic LP burned; outputs meet `min_a`, `min_b`; `a_max=b_max=0` |
| 10, A→B exact output | `b_max>0` is the exact B output and `a_max>0` bounds A input; `shares=min_a=min_b=0` |
| 11, B→A exact output | `a_max>0` is the exact A output and `b_max>0` bounds B input; `shares=min_a=min_b=0` |

The same ordinary Lock also has composable reserve-leg modes. They retain all
state, configuration, actual reserve, predecessor-sibling, capacity and supply
checks, but consume/create only the three state/reserve roles. `owner` must be
the zero Hash and `shares=0`; these modes do not claim ownership of a user's
wallet or select its recipient. Genuine asset Type groups conserve the final
transaction, and an executing user/compositor Lock enforces chosen peers,
destinations and intent limits.

| Mode | Exact reserve-leg contract |
| --- | --- |
| 5, A→B exact input | `a_max>0` is exact A input; `b_max=min_a=0`; `min_b` bounds B received |
| 6, B→A exact input | `b_max>0` is exact B input; `a_max=min_b=0`; `min_a` bounds A received |
| 7, A→B exact output | `b_max>0` is exact desired B output; `a_max>0` bounds A input; both `min` fields are zero |
| 8, B→A exact output | `a_max>0` is exact desired A output; `b_max>0` bounds B input; both `min` fields are zero |

Mode 9 is a composed liquidity deposit. It shares mode 3's quote, maxima,
and LP minimum. The three pool state and reserve Cells lead the pool role
block. The next output holds the exact minted LP shares under the supplied
owner Lock. The funding application checks the funding and any remaining
balances. The [backed claim deposit](claims/README.md#constant-product-liquidity-deposit)
provides a signed example.

The Pool Lock binds the A/B reserves and amount fields to sold and bought
sides before validating a swap. One reserve predicate checks both directions
and both execution contexts. Wallet swaps then check the owner's asset refunds
and change against the actual Cells. [Pool source](pool/src/main.cell)

### Native CKB reserve

The native profile sets `asset_a` to the zero hash and pairs it with the
exact admitted token Type as `asset_b`. The native reserve is the actual
untyped sibling of the pool state, guarded by the bound reserve Lock. Its
capacity equals its measured occupied capacity plus the reserve amount
in shannons. The pool checks this equation on both sides of each
transition and preserves the reserve's occupied capacity.

A native wallet input or output is an empty untyped Cell. Its amount is
capacity above measured occupancy. Wallet modes 1, 2, 10 and 11 support
both directions and amount modes. Modes 0, 3 and 4 initialize the pool,
add liquidity and redeem LP shares. An explicitly selected wallet
funding Cell pays for storage or fees outside the matched reserve and
asset roles. Any LP Cell capacity released by a full burn returns under
the LP holder's Lock.

The native profile also uses the composed swap modes 5 through 8 for
claim-funded swaps. It binds the adjacent claim input, payment to the
holder and separate CKB funding. The native profile covers liquidity
through wallet modes 3 and 4. The pool retains its fixed reserve
layout and permanently locked minimum LP shares.
[Claim-funded native swaps](claims/README.md#claim-funded-native-ckb-swaps)

The optional pool-linked snapshot page supports signed storage growth and
refunds under a separate owner Lock. The pool's tradable reserve and
minimum LP shares retain their existing custody rules.
[Owner-funded native pool storage](native-pool-storage/README.md)

### Same-pool liquidity migration

Mode 13 of the ordinary fixed-fee two-token pool Lock executes one LP
withdrawal, an optional exact-input swap, and a redeposit from the
transient proceeds. The intermediate reserves, LP supply and wallet
balances are calculated inside the Lock using the pool's normal rounding
rules. The LP Type checks net supply against the same final successor.
The pool Lock checks the gross burn and remint and the exact token and LP
amounts returned to the owner. The two reserve Cells and LP Cell preserve
their capacity.

| Index | Input | Output |
| ---: | --- | --- |
| 0 | Pool state | Continuing pool state |
| 1 | Reserve A | Continuing reserve A |
| 2 | Reserve B | Continuing reserve B |
| 3 | Owner's native fee funding | Owner's asset A remainder |
| 4 | Owner's LP Cell | Owner's asset B remainder |
| 5 | | Owner's final LP Cell |
| 6 | | Owner's native change with the 32-byte plan hash |

All other amount fields in the ordinary pool entry witness are zero.
The pool witness's `WitnessArgs.output_type` contains exactly 80 bytes.
The first eight bytes are `CSMIG-V1`. Nine little-endian `u64` words
follow in this order.

1. Rebalance selector, with 0 for skip, 1 for A-to-B and 2 for B-to-A.
2. LP shares to burn.
3. Minimum withdrawn A.
4. Minimum withdrawn B.
5. Exact swap input.
6. Minimum swap output.
7. Minimum newly minted LP shares.
8. Maximum total transaction fee in shannons.
9. Maximum debit from the native funding Cell, including output storage.

Skip requires zero swap amounts. A selected swap must satisfy its signed
limit, and the redeposit must meet the minimum LP mint. The owner signs
the actual inputs and outputs, including the change Cell's CKB BLAKE2b-256
plan hash. The pool verifies the hash before executing the branch. The
plan applies to the signed predecessor and can be requoted off chain for
a new owner signature. Governed-fee and hook-wrapped pool entry policies
retain their existing operation sets.
[SDK verification fixture](../ckb-sdk-builder/README.md#same-pool-atomic-liquidity-migration)

### Migration with a destination-pool rebalance

The fixed-fee pool Lock's mode 14 consumes two distinct pool states and
their four sibling reserves. The holder supplies one source LP Cell and a
native funding input. The source Lock checks the withdrawal against its
live reserves. The destination Lock starts from its own live reserves,
applies the selected exact-input swap or skip, and then computes a rounded
deposit from the resulting balances. Each pool creates one successor.
The output layout is fixed.

| Index | Inputs | Outputs |
| ---: | --- | --- |
| 0–2 | Source state and its reserves | Source successor and its reserves |
| 3–5 | Destination state and its reserves | Destination successor and its reserves |
| 6 | Holder funding | Source LP remainder or untyped capacity refund |
| 7 | Source LP Cell | Destination LP shares |
| 8–9 | | Exact token refunds in destination order |
| 10 | | Holder change with the plan commitment |

The two Lock groups use byte-identical canonical entries and the same pool
code hash. The bounded 80-byte proof has marker `CSXMG-V1` in its
first word. The remaining words use the same order as the same-pool plan.
Withdrawal minima follow the source asset order. The swap selector
chooses the sold asset in destination order, so two pools may list the
same pair in opposite orders. The signed holder change binds the proof.
Both raw pool predecessors are covered by the holder signature. A full
source redemption refunds its LP Cell capacity at the remainder position.

The mode applies to distinct pool Type IDs under the common fixed-fee
policy. Each input group authenticates its own reserves and supply
transition. Both token and LP scripts verify the actual cells. Migrating
between different pool code policies requires a separate admitted
authority and handshake.
[SDK verification fixture](../ckb-sdk-builder/README.md#migration-with-a-destination-pool-rebalance)

### Authorized migration between deployed pool policies

The `migration-policy` package exposes two Lock entries, `export` and
`import`. Each keeps the ordinary fixed-fee lifecycle and admits its own
role in mode 15. The entries compile to different executable code Cells.
Both freeze the same authorization Type ID through the
`migration-deployment` package.

The deployment binds the Type ID before compiling either entry. Reserve
the signed native funding input and compute the Type ID for its first
output. Freeze the two entries with that identity, deploy their code
Cells, and initialize the actual pools. Use the reserved funding input
to publish the immutable authorization Cell at output zero. The Cell
uses the built-in Type ID and the fixed minimum-share Lock, which
always rejects spending. The pool Locks read the authorization as a
CellDep.

The authorization is a 168-byte record. It starts with the eight bytes
`CSPOL-V1`, followed by five 32-byte commitments in this order.

1. Genesis header hash.
2. Source pool Type hash.
3. Destination pool Type hash.
4. Source Lock code data hash.
5. Destination Lock code data hash.

Both Locks bind the authorization's Type, data and immutable Lock before
validating their exact role. A pair of identical code hashes cannot use
mode 15. An approved code hash alone gives no authority over another
pool's Type ID. The holder supplies the same eight input roles and eleven
outputs as the destination-pool plan. The `CSXPL-V1` proof carries the
same signed limits and ends with the little-endian `u64` resolved CellDep
index. The holder signs the transaction containing that dependency and
the change Cell carrying the proof hash.

The source burns old shares against its authenticated reserve and closes
the holder's source position on a full burn. The destination calculates
its own ordered swap and deposit, mints only the derived new shares, and
returns exact unused assets to the holder. The fixture limits this
handoff to distinct fixed-fee pool policies over the same two assets.
A deployment requires a migration-capable Lock at the time of its
creation to use this authority.
[SDK verification fixture](../ckb-sdk-builder/README.md#authorized-pool-policy-migration)
[Native pool SDK](../finance_client/native_pool.rs)

For an exact output `b` from reserves `x,y`, the required A input is exactly
`ceil(x*b*10000/((y-b)*(10000-fee)))`. It must fit the admitted reserve bound and
the user's maximum. Only the desired B amount leaves reserves. Any integer
surplus implied by that input stays in the pool; a larger exact-input quote
cannot be substituted for exact-output semantics. The reverse direction is
symmetric. This permits authentic reserve-to-reserve intermediate flow between
two different pools without manufacturing an intermediate input from an output
of the same transaction or requiring the trader to pre-own the bridge asset.

The immutable fee numerator is 0–1000 with denominator 10000. The swap uses
`floor(y*a*(10000-fee)/(x*10000+a*(10000-fee)))`, so the fee is never rounded
first. Deposits mint `s=min(floor(a_max*L/x),floor(b_max*L/y))` shares and use
`ceil(s*x/L)`, `ceil(s*y/L)` actual assets. Refunds are checked against actual
input amounts and owner outputs. Withdrawals use floor-rounded pro-rata amounts
and cannot reduce supply below the permanently locked 1000 shares.

## Canonical transaction roles

Initialisation first creates a separately funded, untyped bootstrap Cell under
the final controller Lock, with the exact proposed 264-byte state data. Its
spend executes that Lock. The genesis transaction uses input 0 for signed owner
funding, input 1 for bootstrap, and inputs 2/3 for owner assets A/B. Type ID is
anchored to this actual first input and state output index 0. Witness bases are
`input_base=1`, `output_base=0`.

For updates, `input_base` identifies state at +0, actual reserves A/B at +1/+2,
and signed owner funding at +3. Swaps and deposits additionally use owner asset
A/B inputs at +4/+5. Withdrawal instead uses the owner's LP input at +4.

Every operation creates state and reserves at `output_base +0/+1/+2` and owner
asset outputs at +3/+4. The remaining roles are:

| Operation | Further outputs relative to `output_base` |
| --- | --- |
| Initialise | Provider LP +5, locked minimum LP +6, owner fee/change +7 |
| Swap | Owner fee/change +5 |
| Deposit | Provider LP +5, owner fee/change +6 |
| Withdraw part of an LP Cell | Owner LP remainder +5, owner fee/change +6 |
| Withdraw an entire LP Cell | Owner fee/change +5; no zero LP Cell is created |

Fee/change outputs are untyped, empty and locked to the owner. State and reserve
capacity is preserved on updates. Asset wallet refunds preserve their input
capacity. A partial LP remainder preserves its input capacity; full LP
consumption requires the owner's fee/change output to contain at least the old
LP Cell capacity. That refundable capacity cannot pay transaction fees. Funding
pays newly occupied capacity and transaction fees. New minimum-share capacity
is permanently locked together with those shares. The owner signs the exact
final transaction, including its fee and change.

Additional unrelated Cells are permitted within the 32/32 bound. They cannot
replace a canonical role, count as a refund or satisfy another obligation. A
composed transaction may place separate pool role blocks at different bases;
each still executes its own Lock/Type groups against the same transaction.

## Inventory, supply and hostile-builder checks

Reserve identity is stronger than matching data or Lock args. On every update,
each reserve input must have the exact same previous transaction hash as the
state input and the state output index +1/+2. State successors always create
the next such sibling pair. An unsolicited equal-looking reserve from another
transaction therefore grants no inventory, LP or synchronisation credit. Such
donations have no recovery path in this profile; including one as an extra
spend duplicates its custody Lock group and rejects.

The LP Type checks the entire group. Without a matching pool it requires exact
input/output sum equality for transfers and splits/merges. If the pool is
present it always checks
`LP_outputs + previous_supply == LP_inputs + next_supply`, even when LP group
input/output sums happen to be equal. Extra compensating LP Cells cannot hide a
missing mint or burn. Genesis additionally requires the authentic bootstrap
Lock and unique Type ID output. A positive standalone LP destruction with no LP
outputs still runs the input Type group and rejects.

Required full-transaction negatives include correctly signed reserve-only
spending, omitted state, substituted full Script identities, duplicate roles,
same-amount unsolicited reserve substitution, incorrect predecessor sibling,
forged LP, missing or offsetting LP mint/burn, standalone LP destruction with
valid holder authorisation, locked-minimum spending, wrong owner/refund,
incorrect retained-fee rounding, failed slippage, zero-share deposits,
out-of-domain amounts and changed state/reserve capacity. Record the actual
rejecting Script group rather than accepting an unrelated signature failure.

Local CKB-VM execution and a host-maintained predecessor set do not establish
node admission, live-cell contention, finality or human security review. Those
remain separate evidence in the financial profile. External reproduction is
optional under the maintainer's 2026-11-07 decision and is not claimed here.

## Persisted order and actual escrow

The independent `order` and `escrow` packages implement the selected cumulative
pricing policy without maker participation in a fill. The order's built-in
Type ID anchors its unique state. A separately executed bootstrap Lock checks
actual initial escrow and the maker's signed funding/asset inputs. Cancellation
requires a real input under the committed maker Lock; witness naming alone
grants no cancellation authority.

`OrderState` has seven hashes (`order`, `sold_asset`, `requested_asset`, `maker`,
`proceeds`, `remainder`, `network`) at 0,32,64,96,128,160,192; positive
`numerator`, `denominator`, `total_sold:u128` at 224,240,256; `nonce:u64` at 272;
`filled`, `entitlement:u128` at 280,296; `revision:u64` at 312. Total length is
320 bytes. Controller args commit the first 280 immutable bytes. Each quantity
is at most `1_000_000_000_000`, including total maker entitlement
`ceil(total_sold*numerator/denominator)`; a greater total rejects at genesis.
`EscrowData` is 112 bytes: `amount:u128` plus `order`, `controller`, `asset`
hashes, and args commit the 96-byte tail. Its authentic input must be the
preceding state transaction's exact +1 sibling.

The ordinary order Lock entry is
`verify(mode:u64,input_base:u64,output_base:u64,sold:u128,paid:u128,taker:Hash,requested_issuer:Hash)`.
The last witness reconstructs the exact admitted requested-asset Script from
the frozen test-asset code hash, `data2` and its issuer args. Its full hash must
equal the immutable requested identity in every mode, including genesis; the
witness can never select a different requested asset.
Modes 0/1/2/3 mean initialise/partial fill/final fill/cancel. On initialise and
cancel, `sold=paid=0` and `taker` must equal the committed maker. On a fill,
`sold>=1`, `paid>=1`, and the actual maker proceeds must cover
`ceil((filled+sold)*N/D)-entitlement`. This increment must be positive even on a
final fill. Actual overpayment goes to proceeds as a donation and is never
added to the stored entitlement or credited against later fills. A final dust
remainder without an admissible positive-payment fill stays escrowed until
maker cancellation. There is no expiry or implicit clock.

| Operation | Canonical inputs | Canonical outputs |
| --- | --- | --- |
| Initialise (`ib=1,ob=0`) | Maker funding 0, bootstrap 1, maker sold-asset wallet 2 | State 0, escrow 1, maker sold-asset refund 2, maker fee/change 3 |
| Partial fill | State `ib+0`, escrow +1, taker funding +2, taker requested-asset wallet +3 | Successor state `ob+0`, escrow +1, taker sold asset +2, proceeds payment +3, taker requested-asset refund +4, taker fee/change +5 |
| Final fill | Same as partial fill | Taker sold asset `ob+0`, proceeds payment +1, taker requested-asset refund +2, maker capacity refund +3, taker fee/change +4; no state/escrow successor |
| Cancel | State `ib+0`, escrow +1, maker funding +2 | Actual remaining sold asset to committed remainder recipient `ob+0`, maker fee/change +1; no state/escrow successor |

Partial fills preserve state, escrow and refunded requested-wallet capacity.
Final fills return exactly the old state plus escrow capacity in the separate
untyped empty maker-refund output. Cancellation preserves escrow capacity in
the returned sold-asset Cell and refunds at least the old state capacity to the
maker's fee/change output. The taker funds new payment/receive Cells and fees;
maker funding pays cancellation fees. Every recipient is a full committed or
authenticated Lock hash, and every asset is a full configured Type identity.

These basic distinct-output modes admit one order controller per transaction.
That restriction prevents two orders from claiming the same payment through
overlapping role blocks. It is not the two-order shared-output allocation mode;
that mode requires its own complete participating-order and aggregate-credit
contract and execution evidence before admission. A pool may independently
participate in the same final transaction under its own role block.

Order modes 4 and 5 are direct-funded partial/final fills using the same seven
witness parameters. They consume `state, escrow, actor funding` at
`input_base +0/+1/+2`; actor funding is an actual empty, untyped input under the
complete `taker` Lock. No requested-asset wallet input or artificial sold-asset
wallet output is required:

| Direct-funded mode | Outputs relative to `output_base` |
| --- | --- |
| 4, partial | State +0, escrow +1, authentic maker proceeds +2, actor fee/change +3 |
| 5, final | Authentic maker proceeds +0, exact maker state/escrow capacity refund +1, actor fee/change +2 |

The maker's authentic payment still equals `paid` and covers the positive
cumulative increment; immutable terms, current escrow, successor lineage,
requested-asset profile and capacity ownership remain enforced. The sold asset
may flow directly from escrow to a pool reserve, while the requested asset may
come directly from that pool. Actual token Type groups enforce conservation.
The executing actor/compositor Lock owns the buyer's chosen pool/order and net
asset-flow constraints; merely using these order/pool modes does not itself
admit a C1 settlement intent. One order controller remains the basic limit;
shared-payment multi-order settlement needs a separate complete allocation rule.

Order hostile cases must include underpayment with valid taker signatures,
zero-payment increments including terminal dust, excessive fill, changed price,
forged entitlement/remainder, wrong asset/recipient, absent or unsolicited
escrow, stale predecessor, unauthorised cancellation, missing capacity refund
and overlapping multi-order payment claims. Archive the actual rejecting
order/escrow/asset/holder group and keep local stale-input bookkeeping distinct
from node rejection evidence.

## Complete shared-payment allocation

`allocation` and order mode 6 implement the bounded shared-payment profile.
There are one or two actual persistent orders and at most four credit rows.
Every order independently checks the common participant set, authenticated
configuration and complete aggregate payment table; its own ordinary order
policy additionally checks its price, escrow and successor. The Allocation Lock
checks all participants' actual escrow, cumulative entitlement and successors,
as well as real authorisation. This separation keeps the closed executable
projections within their existing budgets.

The one consumed `AllocationData` descriptor is global input 0, untyped and
exactly 416 bytes. Its Lock args are exactly the full data hash. The immutable
header consists of `authorizer`, `allowed_order_code`, `network` hashes at
0,32,64; `auth_input`, `change_output`, `order_count`, `credit_count:u64` at
96,104,112,120; and `order0`, `order1` hashes at 128,160. The `credits` field is
`[CreditRow; 4]` and begins at byte 192. Each packed 56-byte row has the complete
order Type hash, global output index `u64`, and credit amount `u128`. Pass all
224 row bytes under the `credits` key to the generated `AllocationData` encoder.
The Lock reads the row fields as `credits[row].order`,
`credits[row].output_index`, and `credits[row].amount`.

The participant list matches the actual inputs using the current Order code,
`data2`, full built-in Type ID and exact args shape, in global-input order.
Duplicate, omitted or foreign members reject. Credit rows are strictly ordered
by participant ordinal then output index; repeated `(order, output)` keys
reject. Unused participant/row fields are all zero. Each row derives its full
requested-asset Type and proceeds Lock from that actual order's authenticated
immutable terms, and matches both against the real payment output. Every row
referencing one global output contributes to the same aggregate; total credited
units cannot exceed that output's actual amount. Each order's total credited
units must cover its positive cumulative entitlement increment. Overpayment is
a donation and cannot alter later entitlement.

[`valid_rows`](allocation/src/main.cell) reads the amount from
`ckb::output::<AssetData>(output_index).data.amount` and sums every credit with
that `output_index` before comparing the sum with the physical output. The
[finance allocation fixture](../../tests/finance_allocations.rs) executes a
shared payment with two orders and separately exercises aggregate underpayment.
The generic `replace` syntax lists its data, Lock, Type Script and capacity
treatments in the [authoring grammar](../../docs/CELLSCRIPT_AUTHORING_GRAMMAR.md#ordinary-successor-relations).
The [successor fixture](../../tests/authoring_replace.rs) executes the
`data = same except { ... };` and `lock = same;` form in CKB-VM.

Mode 6 keeps the existing seven order witness parameters. Input roles are
state/escrow/empty allocator funding at `input_base +0/+1/+2`; output roles are
the authentic successor state/escrow at `output_base +0/+1`. `taker` must equal
the complete Allocation Lock hash of actual input 0, whose code/hash type/args
are independently verified. `paid` equals this order's aggregate table credit,
not the complete shared output amount. The mode remains a partial fill;
ordinary single-order final fill/cancellation retain their separate contracts.

Allocation `verify(operation:u64,auth_index:u64)` has two explicit operations:

- `0` executes the complete table. The witness index equals header `auth_input`.
  That input must execute the profile's pinned upstream
  `secp256k1-blake160-sighash-all` code
  `709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649`,
  `data2`, exactly 20 args bytes, and the complete committed authorizer Lock
  identity. The designated empty, untyped authorizer change preserves at least
  the descriptor capacity. This is the exact code used by the local upstream
  system-script dependency; it is not a public-network deployment claim.
- `1` cancels a stale/abandoned funded intent with a real authorizer input at
  the witness index. Every Cell in this Allocation Lock group is returned at
  its corresponding global output ordinal with unchanged full Type, data and
  capacity, under the authorizer Lock. Separate standard funding pays fees.
  No order peer or successful payment is inferred from this recovery operation.
  An accompanying order still independently verifies the full allocation table.

Compile the allocator after materialising the actual asset/escrow identities,
then materialise its exact code hash into the deployment package and refreeze.
The test requires the allocator ELF bytes to stay unchanged by its unused
self-hash input. Only then compile the order package. `allowed_order_code` is
data supplied after the order executable exists; every real order checks it
against its own executing code, avoiding a static deployment hash cycle.

The full-transaction C2 owner is
[`tests/finance_allocations.rs`](../../tests/finance_allocations.rs). Its admitted
maximum executes two orders with all four rows, two authentic shared payment
outputs and 32 transaction inputs/outputs. It also retains genuine rebound
tables, aggregate underpayment, omitted/duplicate members, wrong asset and
recipient, nonzero padding, fifth-row/33-input rejection, stale intent recovery
and altered type/data/capacity refunds. Local stale-input observations remain
separate from VM accepted/rejected transactions and node evidence.
