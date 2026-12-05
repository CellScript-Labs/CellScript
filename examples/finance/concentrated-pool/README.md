# Concentrated pool identity and reserve custody

This package implements permissionless creation and idle reserve donations for
the fixed-fee profile in [FIN-11](https://github.com/CellScript-Labs/CellScript/issues/61).
Every pool shares one exact Type Script ELF. The transaction that creates the
pool supplies its initial identity. Each continuing transaction spends only
that pool's state and its own two reserves.

## Key and genesis encoding

The first 200 bytes of `PoolState` are the canonical `PoolKey`. The five
32-byte fields are the full Type Script hashes of assets A and B, the network
domain, the deployment digest and the extension identity. The five following
little-endian `u64` fields are the key version, fee mode, fee in basis points,
tick spacing and extension permissions. The assets are distinct and sorted
lexicographically by their raw Script hash bytes. Each asset uses the exact
configured finance asset verifier with CKB `Data2` identity. The deployment
digest is CKB BLAKE2b-256 of the asset, reserve Lock and state Lock ELF data
hashes in that order.

Version 1 admits fixed fees from 0 to 1,000 basis points, tick spacing from 1
to 4,096 and zero extension identity and permissions. Each genesis fixes the
price at the encoded price of its initial tick. The tick root, active
liquidity, balances and revision start at zero. The admitted price domain is
defined by the [concentrated arithmetic package](../concentrated-math/README.md).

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

## State and reserve rules

The state occupies 472 data bytes. The state Lock arguments name the full
pool Type Script hash and require exactly one group input carrying that Type.
The Type independently checks the state Lock code and arguments. Two reserves
immediately follow the state in the transaction's global outputs. Each reserve
stores its amount, pool Type hash, controller Lock hash and asset Type hash.
The exact reserve Lock and asset Type run against the same transaction.
Continuations check that the reserve inputs came from the state input's
transaction at output indices one and two past the state's index.

Each asset has separate principal, position fees, protocol fees, extension
fees, backed claims and idle surplus. Their checked sum must equal the actual
reserve amount. The current continuation admits idle donations and preserves
the pool key, price, tick, root, other balance fields and all three Cell
capacities. It increments the revision and increases at least one surplus.
An unsolicited Cell carrying the exact reserve Lock and data earns no balance
credit. It cannot replace the authenticated reserve input.

## Reproduce

Compile the asset Type, reserve Lock and concentrated state Lock. Pin their
actual data hashes and the selected network domain in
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
revision, fee, tick spacing and occupied capacity. The native witness encoder
supplies the global state input and output coordinates. The test signs all
owner input groups with the CKB secp Lock and checks all participating groups.

| Case | Full transaction cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Pool A genesis at output 0 | 1,816,639 | 2,506 | 193 |
| Pool B genesis at output 1 | 1,805,952 | 2,639 | 209 |
| Pool A idle donation | 1,976,777 | 2,638 | 193 |
| Pool B idle donation | 1,957,177 | 2,638 | 193 |

The deployed fixture pool ELF is 49,416 bytes. Occupied state capacity is
61,000,000,000 shannons. The test bounds a transaction at 5,000,000 cycles,
4,096 serialized bytes and 512 witness bytes, and the pool ELF at 64 KiB.
The two donation transactions are built against the same live set and have
disjoint inputs. Rejections cover reversed assets, cross-domain keys, wrong
deployment identity, a missing pool CellDep, duplicate state, edits to raw
`since`, reused identity from another OutPoint, a lookalike reserve, changes
to fees or reserve capacity, reclassification as position fees, idle surplus
redemption, and reserve spend without a pool transition.

The fixture writes source, ELF, CellDep and signed transaction identities
to `target/finance-protocol-evidence/concentrated-pool/`. The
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

The run on CKB revision `f7fa4436737756f97a24e254f22c13a36316ecea`
committed nine transactions. Both donations were included at height 114.
Signed dry-run and transaction-pool cycle counts agreed in all four pool cases.

| Case | Node cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Pool A genesis at output 0 | 1,789,277 | 2,543 | 193 |
| Pool B genesis at output 1 | 1,795,849 | 2,676 | 209 |
| Pool A idle donation | 1,934,081 | 2,675 | 193 |
| Pool B idle donation | 1,965,538 | 2,675 | 193 |

The shared pool ELF was 49,416 bytes and both state Cells had an occupied
capacity of 61,000,000,000 shannons. The SHA-256 of the run's
`finance-node-report.json` was
`7cc987fd415c4f2c2f170cb1df12543c4f3f41e047abe794c0b3e26ccc51a1c4`.
The fixture checked the fixed cycle and size bounds. Frozen wall-clock
timing profiles were outside this run's scope.

Concentrated-pool reorganization coverage, external review, extension
execution, active positions and swaps remain open in the
[roadmap record](../../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md).
