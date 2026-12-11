# Concentrated pool identity and reserve custody

This package implements permissionless creation, funding for multiple positions,
liquidity changes, reserve donations, fee settlement and wallet-funded swaps for
the fixed-fee profile in [FIN-11](https://github.com/CellScript-Labs/CellScript/issues/61).
Pools in a deployment share one exact Type Script ELF. The creation
transaction supplies the initial pool identity. Each continuing transaction
spends that pool's state and its two custody reserves, together with the
funding Cells.

## Key and genesis encoding

The first 200 bytes of `PoolState` are the canonical `PoolKey`. The five
32-byte fields are the full Type Script hashes of assets A and B, the network
domain, the deployment digest and the extension identity. The five following
little-endian `u64` fields are the key version, fee mode, fee in basis points,
tick spacing and extension permissions. The assets are distinct and sorted
lexicographically by their raw Script hash bytes. Each asset uses the exact
configured finance asset verifier with CKB `Data2` identity. Start the
deployment digest with CKB BLAKE2b-256 of the asset, reserve Lock, state
Lock and position Type ELF data hashes in that order. Hash the result
followed by the funding receipt Type ELF data hash. Hash that result
followed by the swap receipt Type ELF data hash.

Version 2 admits fixed fees from 0 to 1,000 basis points, tick spacing from 1
to 4,096 and zero extension identity and permissions. Each genesis fixes the
price at the encoded price of its initial tick. The regular entry starts
with zero tick root, liquidity, balances, fee growth and revision. See the
[concentrated arithmetic package](../concentrated-math/README.md) for the price domain.

The pool Type uses the exact deployment ELF hash, `Data2` hash type and these
32-byte arguments.

```text
CKB_BLAKE2B_256(
  first_global_CellInput_molecule_bytes[44]
  || state_global_output_index_le_u64
  || CKB_BLAKE2B_256(canonical_pool_key[200])
)
```

The first input commits the complete previous OutPoint and its raw `since`.
The creating transaction contains exactly one output under the derived Type.
A different valid origin can create a second pool with the same key. A quote
or position identifies a particular pool by its complete Type Script hash.
The network domain is a deployment input shared by the verifier and client.
The client resolves candidates from its selected chain's live Cells.

## Funded genesis

A fixed-fee deployment can select `verify_with_funded_genesis` in both the
pool and Position packages. The wallet signs one transaction that spends an
untyped funding Cell at input 0 and its two asset Cells at inputs 1 and 2.
The transaction creates the pool at output 0, its reserves at 1 and 2, the
first Position at 3, the asset refunds at 4 and 5, and capacity change at 6.
The same wallet Lock owns the funding, Position and refunds. The pool and
Position derive their identities from the actual first input. A committed
funded genesis has revision zero, both initial ticks, and exact principal
in each reserve. Fee inventory, fees owed and fee growth begin at zero.

The pool checks the admitted deployment, reserve custody, first tick root,
asset debits and refunds, and the capacity refund's Lock. The exact Position
Type verifies its origin, ownership and rounded principal. The SDK checks
the wallet's maximum contributions against the initial quote before signing.
Cold tick replay reconstructs both leaves from the committed first Position
and verifies the result against the pool's root.

[Reproduce the atomic and sequential comparison](../../ckb-sdk-builder/README.md#concentrated-funded-genesis)

## State and reserve rules

The state occupies 504 data bytes. The state Lock arguments name the full
pool Type Script hash and require exactly one group input carrying that Type.
The Type independently checks the state Lock code and arguments. Two reserves
immediately follow the state in the transaction's global outputs. Each reserve
stores its amount, pool Type hash, controller Lock hash and asset Type hash.
The exact reserve Lock and asset Type run against the same transaction.
Continuations check that the reserve inputs came from the state input's
transaction at output indices one and two past the state's index.

Each asset has separate principal, position fees, protocol fees, extension
fees, backed claims and idle surplus. Their checked sum must equal the actual
reserve amount. Each balance term is bounded before summation.

An idle donation preserves the pool key, price, tick, root, global growth,
other balance fields and all three Cell capacities. It increments the
revision and increases at least one surplus balance. For an active
donation, each donated asset increases its position-fee inventory. That
asset's Q64 fee-growth counter increases by the integer floor of
`donated * 2^64 / active_liquidity`. The pool keeps principal, idle surplus
and the other liability balances intact. An unsolicited Cell carrying the
exact reserve Lock and data earns no balance credit. The input reserve must
have the authenticated predecessor OutPoint.

Fee settlement spends the continuing position together with the pool and the
two reserves. Its two current tick openings use the pool-input witness's
`WitnessArgs.output_type` field. The field contains exactly 1,026 bytes in
lower-then-upper order. Each opening contains a 65-byte packed tick and fourteen
32-byte siblings in leaf-to-root order. The pool checks both paths against its
predecessor root. The position Type computes the fee checkpoints, whole fees
and fractional carry from those same openings. A payment debits the corresponding fee inventory and
continuing reserve. Nonzero payments require an exact wallet asset Cell at
global output `state_output + 4` for A and `state_output + 5` for B.
Settlement preserves principal, liquidity, price, tick, root, global fee growth,
other liabilities and all three custody Cell capacities.

Later openings and liquidity changes to an existing position use a 1,188-byte
payload in the same witness field. It contains the lower update, the upper update and the
32-byte intermediate root. Each update contains the 65-byte predecessor
tick, the 65-byte successor tick and fourteen 32-byte siblings. The lower
path opens the predecessor root. The upper path opens the intermediate root
after the lower change. The pool checks both paths and the active-liquidity
delta against the actual state Cells. The position Type checks principal
rounding and the fee account against the same pool and witness. Withdrawals
pay the owner using the same A and B output coordinates as fee collection.
Fee inventory stays constant during a funding change.

The [swap receipt](../concentrated-swap/README.md) verifies the wallet trade
and the tick traversal against the same pool predecessor and successor. The
pool continues to check both reserves and the exact custody transition.

## Governed fee profile

The optional `verify_governed` Pool Type binds the full Type hash of a
live [fee policy](../concentrated-fee-policy/README.md) in the immutable
pool key. The key also commits the network, fee ceiling and permission
for an operation-scoped exact-output rate. Pool creation checks the
policy's code, network and both configured rates. The state layout is
the same 504-byte layout used by fixed-fee pools.

The pool pins the governed swap receipt as its swap verifier. Each
receipt verifies the live policy's version and applied rate from the
signed transaction's CellDeps. It applies that rate to every swap
step and allocates the fees to the active LP positions. The governor
can revise the rate schedule through the policy Cell's own signing
Lock and Type. The pool's principal, reserves and positions keep
their existing owners and settlement rules.

## Protocol treasury profile

The optional `verify_treasury` Pool Type binds the exact
[treasury fee policy](../concentrated-fee-policy/README.md#protocol-share-and-beneficiary).
Fee-producing trades allocate the protocol share to the corresponding
reserve's protocol-fee balance. LP fee growth receives the rest.
Both balances are included in the real reserve total.

The pool pins the treasury receipt code. A collection receipt can
only reduce the two protocol-fee balances, in amounts paid to the
policy's signing beneficiary. The pool validates the actual reserve
predecessors and successors using the same custody checks as for a
swap. A partial collection preserves its remaining liability.

## Independent protocol treasury profile

The `verify_external_treasury` Pool Type requires an
[independent vault](../concentrated-fee-vault/README.md) in the genesis
transaction and keeps both pool protocol balances at zero. A fee-producing
trade sends the protocol share directly to the vault. The pinned receipt
verifies the same fee tape and LP growth as the in-pool profile, and verifies
the exact increase in the vault's sold asset. Beneficiary collection consumes
only the vault's own state and reserves together with a signing input.

## Reproduce

Compile the asset Type, reserve Lock, concentrated state Lock, position
Type and both [settlement entries](../concentrated-swap/README.md#swap-and-fund-an-existing-position).
Pin their actual data hashes and the selected network domain in
[`concentrated-deployment`](../concentrated-deployment/src/lib.cell) before
locking and freezing the pool. The tracked zero bindings fail admission.
Keep the pinned source, lock, compiler and checker identities, checked
artifact bundle and deployed CellDeps together.

```sh
cargo test --locked -p cellscript --test finance_concentrated_pool -- --nocapture
```

The fixture freezes the exact dependencies and independently verifies each
lowering record and ELF. The [Rust client](../../finance_client/concentrated_pool.rs)
derives the Type from the same raw origin, compares the canonical key with
the generated Cell-data encoder, and checks live candidate Type, Lock, key,
revision, fee, tick spacing, global fee growth and occupied capacity. The native witness encoder
supplies the global state input and output coordinates. The test signs all
owner input groups with the CKB secp Lock and checks all participating groups.

| Case | Full transaction cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Pool A genesis at output 0 | 1,792,432 | 2,538 | 193 |
| Pool B genesis at output 1 | 1,814,038 | 2,671 | 209 |
| Pool A idle donation | 1,933,783 | 2,670 | 193 |
| Pool B idle donation | 1,979,008 | 2,670 | 193 |
| Active donation with both assets | 2,003,138 | 2,670 | 193 |
| Next active donation with one asset | 1,992,277 | 2,670 | 193 |

The archived donation-only fixture pool ELF was 60,696 bytes. The
pool ELF with multiple positions is 120,864 bytes under a 128 KiB fixture
ceiling. The position ELF with transfer and closure is 104,400 bytes under
its 104 KiB ceiling.
Occupied state capacity is 64,200,000,000 shannons. The test bounds a
transaction at 5,000,000 cycles. The original paths retain the 4,096-byte
transaction and 512-byte witness ceilings. Fee settlement uses 4,352 and
1,280 bytes respectively. Funding changes use 4,608 and 1,536 bytes.
The two donation transactions are built against the same live set and have
disjoint inputs. Rejections cover reversed assets, cross-domain keys, wrong
deployment identity, a missing pool CellDep, duplicate state, edits to raw
`since`, reused identity from another OutPoint, a lookalike reserve, changes
to fees or reserve capacity, reclassification as position fees, idle surplus
redemption, and reserve spend without a pool transition.
The archived donation-only fixture started from a seeded active
predecessor. The current [first-position path](../concentrated-position/README.md)
builds the active predecessor by spending a real empty pool and both
reserves. The pool computes the two funded boundary leaves directly
through empty siblings. The exact position Type binds the owner and the
consumed pool OutPoint. A following donation spends the opened pool and
its reserves while keeping the position live.

The fixture writes source, ELF, CellDep and signed transaction identities
to `target/finance-protocol-evidence/concentrated-pool/`,
`target/finance-protocol-evidence/concentrated-position-funding/`,
`target/finance-protocol-evidence/concentrated-multiple-positions/` and
`target/finance-protocol-evidence/concentrated-transfer-close/`. The
[archive replay procedure](../../../docs/CELLSCRIPT_FINANCE_ARCHIVE_REPLAY.md)
verifies the bytes in a fresh CKB-VM context. The missing CellDep case
checks the script loader separately.

## Pinned private-node execution

The [finance node fixture](../../ckb-sdk-builder/README.md#concentrated-pool-node-fixture)
creates two pool states under one deployed Type Script ELF. Four distinct
issuer keys produce four genuine asset Types. The pools use fee and tick-spacing
profiles of 30 basis points with spacing 60 and 9 basis points with spacing 10.
Their state Cells occupy global genesis outputs 0 and 1 respectively.

The fixture supplies generated entry witnesses, builds and checks the
ProtocolBundle, resolves actual code CellDeps, signs with the upstream SDK
and preflights each complete transaction. It submits the two disjoint
donations before mining. After confirmation it rebuilds the state index
from CKB blocks. It checks both successor OutPoints and their exact bytes
against live-cell RPC responses, along with revision and occupied state
capacity. It independently reads the two reserves and the corresponding
wallet change for each pool and reconciles each asset against its issued
supply.

The version 2 run on CKB revision `f7fa4436737756f97a24e254f22c13a36316ecea`
recorded eleven committed cases. Both idle donations first entered block
118. The fixture rolled back to height 115 and re-included both original
signed donations at height 119. The rebuilt histories and live Cell
readers agreed on zero growth in both assets for both pools. Signed
dry-run and transaction-pool cycle counts agreed in all four initial pool
cases.

| Case | Node cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Pool A genesis at output 0 | 1,838,163 | 2,575 | 193 |
| Pool B genesis at output 1 | 1,794,008 | 2,708 | 209 |
| Pool A idle donation | 1,947,578 | 2,707 | 193 |
| Pool B idle donation | 1,970,393 | 2,707 | 193 |

The shared pool ELF was 60,696 bytes and both state Cells had an occupied
capacity of 64,200,000,000 shannons. The SHA-256 of the run's
`finance-node-report.json` was
`44db33c401a737fa9ae6ceeb20e1c2cb88d5125ee9d557f1d7d054d221e70a7e`.
The fixture checked the fixed cycle and size bounds. Frozen wall-clock
timing profiles were outside this run's scope.

The opening run on the same pinned CKB revision recorded 13 committed
cases. After re-including the two idle donations, it opened the first
range on pool A and then donated to its active liquidity.

| Current opening fixture | Node cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| First owner-bound position | 2,275,016 | 3,166 | 237 |
| Donation after opening | 1,980,250 | 2,744 | 193 |

Both cases used the actual SDK-signed transactions. Dry-run and
transaction-pool cycles agreed. The pool ELF is 87,816 bytes under an
88 KiB opening-fixture ceiling. The SHA-256 of this node report is
`39fb692d868685da899f8d52f9f9db125be1d07c01c28ac9e3e18b2ca0b3134f`.

Additional positions, live withdrawal and fee collection, swaps,
extension execution and external review remain open in the
[roadmap record](../../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md).
