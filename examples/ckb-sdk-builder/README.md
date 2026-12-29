# CellScript ckb-sdk Builder Cookbook

This crate is a cookbook wrapper around the formal CKB adapter crate:

```text
crates/cellscript-ckb-adapter
```

It is intentionally outside compiler core and must not grow a second adapter
implementation.

It demonstrates the boundary:

- CellScript emits an `ActionPlan` through `cellc action build --json`.
- The formal adapter crate materializes a `ResolvedActionTx` with CKB packed
  types.
- `ScriptSpec` constructs arbitrary `ckb_types::packed::Script` values and
  records script hash / args evidence without inventing a second encoding.
- `ScriptRef` reads lock/type scripts back from packed `CellOutput` values so
  adapters can compare live outputs with expected scripts.
- `ScriptCodeDep` binds script code hash / hash type to explicit CellDeps and
  rejects missing or wrong-dep cases before RPC submission.
- `ActionPreview` emits frontend-ready JSON data for consumed inputs, created
  outputs, lineage, witnesses, warnings, and estimated fee without rendering UI.
- `AcceptedActionReport` records cycles, tx-pool acceptance, optional submitted
  tx hash, tx size, occupied capacity, fee, and lineage after node checks.
- `place_entry_witness_payload_before_signing` preserves the existing
  `WitnessArgs.lock` and `output_type` fields while placing the compiler-emitted
  `CSARGv1` payload in canonical `WitnessArgs.input_type`. Call it before any
  lock-script signer because the signature commits to the complete witness.
- `ckb-sdk-rust` owns transaction building, signer integration, RPC cycle
  estimation, tx-pool acceptance, and optional submission.

The placement step is explicit:

```rust
let witness = place_entry_witness_payload_before_signing(
    &base_witness_args,
    EntryWitnessPlacementAbi::WitnessArgsInputTypeV2,
    entry_payload,
)?;
```

`entry_payload` is the raw output of `cellc entry-witness`; the resulting
serialized `WitnessArgs` is the transaction witness. A raw `CSARGv1` payload,
`output_type` alias, or post-signing mutation is not compatible with the 0.23
CKB entry ABI.

The cookbook tests are offline and do not require a running CKB node. Focused
local-node evidence lives in `scripts/cellscript_ckb_adapter_acceptance.sh`.

## Build a governed fee deployment

`finance_fee_deployment` builds a constant-product pool, FeeState and
protocol treasury into a new local directory. Pass the intended chain ID and
genesis header hash, the two full authority Lock hashes, the protocol share
in basis points and the rate route. The command uses the same fee entry
construction as the signed CKB-VM fixtures.

```sh
cargo build --locked -p cellscript --bin cellc
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_fee_deployment -- \
  target/governed-fee-developer target/debug/cellc "$CKB_CHAIN_ID" "$CKB_GENESIS_HASH" \
  "$GOVERNOR_LOCK_HASH" "$BENEFICIARY_LOCK_HASH" 2500 state-type
```

The default Developer export captures the locked source closure and writes
each ELF, its runtime ABI metadata and its frozen context. Every report
records the selected entry and assurance. Architect exports add independent
machine checking and both evidence sidecars. The commands below export to
a fresh directory and compare both modes with the same `cellc`.

```sh
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_fee_deployment -- \
  target/governed-fee-architect target/debug/cellc "$CKB_CHAIN_ID" "$CKB_GENESIS_HASH" \
  "$GOVERNOR_LOCK_HASH" "$BENEFICIARY_LOCK_HASH" 2500 state-type --artifact-assurance independent
cargo run --locked -p cellscript-tools -- check-finance-fee-export \
  target/governed-fee-developer target/governed-fee-architect --cellc target/debug/cellc
```

The comparison requires identical ELF bytes, entry metadata and frozen
contexts, zero Developer sidecars and both Architect sidecars for every ELF.
It recompiles every Developer entry with its frozen lock and runs standalone
production verification with source checks on every Architect ELF.

For the child route, use `child:7` when the deployment's swap transaction
places the callback at zero-based CellDep index 7. Choose the index that
matches the actual builder's CellDep order. The build pins that index and
the callback's exact code hash. The State Type build has no callback CellDep.
Both routes use the same pool artifact name `fee_pool` and Lock entry
`verify_fee`.

To enable extension settlement, append the full extension authority Lock
hash, maximum charge and maximum rebate after the rate route. The limits
are integer units of the asset sold, with shannons for native CKB. This
configuration also exports `extension-state.elf` and `extension-vault.elf`
and records the authority, limits and both code hashes in `deployment.json`.
The swap builder uses `constant_product_extension_settlement` to encode the
signed debit cap and adjustment. [Extension settlement](../finance/extension-fees/README.md)

The directory contains package snapshots, a `Cell.lock` for each executable
package, and the selected artifact outputs. `deployment.json` records the role
hashes, route and code identities after all artifacts have been written. The command
requires an unused output directory and exports local files. An actual chain
deployment assigns OutPoints by submitting transactions. [Vault and fee rules](../finance/protocol-fees/README.md)

When verifying an export after moving it, pass the absolute original export
directory and the current export directory as `--source-remap` arguments
alongside `--verify-sources`. [Verifying relocated sources](../../docs/wiki/Tutorial-06-Metadata-Verification-and-Production-Gates.md#verify-an-artifact)

## Disposable financial node example

For the full first-party suite, follow the
[Roadmap I reproduction steps](../../docs/reports/0.40/DEFI_ROADMAP_ACCEPTANCE.md#reproduction).
The [runner](../../scripts/cellscript_finance_roadmap.sh) lists profiles with
`lanes`, freezes candidate identities with `pilot`, runs both assurance
modes with `pair LANE` and checks the full set with `validate`. The pilot
preserves the existing numeric ceilings. Keep each failed attempt and use
new directories for both modes of any repeat.

On 2026-11-07 the maintainer made external reproduction optional, cancelling
the mandatory named outside developer's clean-checkout report and transaction
evidence. No external reproduction is claimed. The technical gates remain in the
[current profile decision](../../docs/CELLSCRIPT_FINANCE_PROFILE.md#ownership-and-acceptance).

`finance_node` runs the public Rust adapter against a temporary pinned CKB node.
It compiles the ordinary packages under `examples/finance`, generates their
metadata and TypeScript SDK manifests, materializes a ProtocolBundle,
resolves actual live Cells and code dependencies, signs issuer and holder Lock
groups with the upstream SDK secp256k1 signer, submits, mines, and checks the
committed transaction and confirmation depth. The Rust application reuses
`examples/finance_client` for quotes, immutable economic constraints, and its
durable submission journal.

The default developer mode, `--artifact-assurance compiled`, builds each
authored executable from its frozen package and lock. It checks the local
artifact, metadata, SDK ABI and deployment identities before materializing
the transaction. Compiled mode omits lowering and source-map sidecars.
Its ProtocolBundle inputs and reports are written at the run root alongside
the `packages/` and `artifacts/` directories. Run
`cellc protocol bundle replay <input>` there to replay admission from
the locked source snapshot. The SDK uses the trusted
local admission digest when materializing a compiled report.

Run the same command with `--artifact-assurance independent` and a fresh
run directory for Architect acceptance. This mode produces the sidecars
and uses the standalone checker when admitting each authored artifact.
Its ProtocolBundle inputs and reports are stored under `artifacts/`.
Both modes resolve live inputs and code dependencies against the node with
the same adapter, preserve the same witness bytes and apply the same signing,
dry-run, inclusion and confirmation rules.

Prerequisites are the repository toolchain, a locally built `target/debug/cellc`,
the existing sibling `../ckb-sdk-rust` checkout at `v5.1.0`, and the node source
and binary matching `scripts/ckb_acceptance_pin.json`. The example checks the
source revision and binary version, records binary hashes, and uses the actual
genesis **header** hash as the financial network domain. Pass absolute paths
when using a different acceptance output directory:

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /absolute/path/to/pinned-ckb-source \
  --ckb-bin /absolute/path/to/pinned-ckb \
  --cellc /absolute/path/to/cellc \
  --lane complete \
  --run-dir target/finance-node/reference
```

Use a fresh run directory. The defaults use the existing local acceptance
source at `target/source-contract-acceptance/ckb-pinned` and binary at
`target/ckb-cellscript-acceptance/1793922591-production-726194/ckb-runtime/ckb`.
The executable stops its node when it returns. Its deterministic private keys
are disposable local-example keys and must never receive real funds.

The reference flow issues two enforcing assets, initializes a Type ID anchored
pool with genuine LP issuance, swaps in both directions, redeems part and then
all circulating LP, and retains the locked minimum. Two candidate builders
first receive real tx-pool preflight acceptance against the same predecessor;
after one commits, the second receives an actual stale-input rejection. The
unknown-submission case deliberately discards a successful send acknowledgement
and restores only the original transaction's observation capability from disk.
This is explicitly a client fault injection, not a claim that an organic RPC
timeout occurred. Bootstrap mined funding and code deployment use the template
always-success Script; financial assets, reserve custody, and LP authorization
execute their compiled verifiers and real holder signatures.

The complete lane also executes two distinct makers' orders, including
cumulative partial/final fills, donation handling, cancellation and capacity
refunds. It issues a third genuine asset and runs exact-input and exact-output
routes through two different X/Y and Y/Z pools. Public `RouteLeg` quotations
bind complete pool and asset identities; the user supplies no Y inventory.
Both route operations and their authorized unwraps use the checked bundle and
durable journal.

C1 creates another authentic pool and order. A user funded only with A spends
pool A to produce the maker's actual B payment and receives the order's A with
net profit. The combined transaction commits, the user unwraps residual A and
capacity, and the maker cancels the remaining order. C2 authenticates two orders
sharing one aggregate payment of 12, then four credit rows sharing two payments
of 6 each at 32 actual inputs and outputs. A competing plan first passes node
preflight, becomes stale after the other fills, and refunds its four original
Cells with type, data and capacity preserved. The allocation deployment checks
that pinning its own otherwise unused code hash does not change its ELF before
compiling the orders that authenticate it.

`--lane pool-route` omits order, C1 and C2 dependencies while retaining the
pool/LP lifecycle and pure two-pool routes. Funding an intent containing one
asset has one custom Script group; it uses the ordinary action adapter, actual
candidate constraint checks and upstream signing/RPC flow. Its report explicitly
records that this funding step has no ProtocolBundle or durable recovery journal.
Multi-group execution and unwrap use the full checked bundle/recovery path.
Additional pools retain their own circulating LP; the final locked-minimum
check selects the original pool's complete LP Script identity.

An additional profile changes actual issuer and owner keys, fee and reserves:

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --lane complete --profile second --fee-bps 50 --pool-nonce 2 \
  --reserve-a 200000 --reserve-b 600000 \
  --run-dir target/finance-node/second
```

`finance-node-report.json` preserves complete signed transactions, input Cell
contexts, compiled source and binary hashes, node admission and commitment
observations, journal references, and available cycles/size/capacity/timing
metrics. The report labels unavailable VM stack measurements explicitly.
Package snapshots, four-file artifacts, generated SDKs, journals, and node logs
are retained in that run directory. These focused runs do not run gates or CI,
freeze complete financial budgets, establish a security review, or substitute
for a developer who did not implement this example. Exact report cases and
compiled source hashes define what each particular run established. Complete
adversarial coverage, all operation budgets and independent developer acceptance
remain separate work; a listed happy-path node flow does not establish them.

## Optional measured resource ceilings

Run the exact reference profile with the reviewed file to enforce the recorded
operational envelope after execution:

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --lane complete \
  --resource-limits examples/ckb-sdk-builder/finance-node-resource-limits.json \
  --run-dir target/finance-node/resource-validation
```

The closed JSON schema pins profile parameters, compiler version, node binary,
network identity, every verifier ELF, and each case occurrence/status. Complete
retained signed transaction and witness bytes, capacity, fee and available full
transaction RPC cycle results have integer ceilings. `rpc_cycles` is the largest
available complete-transaction estimate/preflight/commit result in a case; it is
not a sum of RPC work. Every pure quote call has a separate nanosecond sample and
occurrence ceiling. Every successful `Backend::build` has another sample covering
capacity balancing, `ResolvedActionTx` assembly and existing packed materialization.
The latter excludes pre-call metadata data/witness encoding, post-build mutation
and signing. Artifact checks and actual live/dependency RPC resolution remain a
measured aggregate. This seeded profile does not use dynamic indexer discovery.
Unavailable VM stack/memory and separately unmeasured encoding metrics stay null.

Two serialized contender patterns retain monotonic window start/end times.
Each actually calls normal SDK `send_transaction` twice: A commits, and the
same previously signed B is deliberately sent after its predecessor is consumed
and its optional preflight already reports stale. The second send must return
the actual stale/dead-input RPC error. Each records two offered candidates, two
submission attempts, one commit, one submission conflict and zero new economic
retries. These are private-node preflight-bypass experiments, not simultaneous
contenders or network-capacity measurements. The three invalid financial Script
probes still use dry-run only and are never sent.

Ceilings never widen automatically. The declared rules use 25% integer headroom,
three times observed stage duration plus 25 ms, a fixed 1000 ms additive allowance
for durable journal and contention-window experiments, and three times quote/
packing duration plus 1000000 ns. They describe single-host samples with recorded
machine context, not percentiles, timeout mechanisms or a universal throughput
guarantee. A failed resource check preserves `execution_status`, every committed
transaction and all violations, then returns an error. This does not authorize
repeating a committed economic operation.

The [v1 file](resource-limits-history/finance-node-resource-limits-v1.json) and
[explicit v2 decision/history](resource-limits-history/decision-v2.json) preserve
the initial independent timing failures. Only journal/window allowance changed;
all other existing ceilings, including quote/packing limits, were retained.
The second v2 pilot also exceeded three retained stages at the 32-cell case;
those failures were recorded without widening their limits. Functional node
success and `resource_budget_validation.status` must be read separately.

The fresh `reference-operational-v2-validation` run passed all 68 case occurrences
and the frozen measured envelope, with 25 quote and 60 packing/build events.
Its report and hash are recorded in the decision history. This establishes that
particular reference run; the second-profile pilot's three preserved timing
failures remain open evidence against those ceilings.

The earlier 68-case reports hashed the active `target/debug/cellc` path at the
end of a run. That does not prove the same CLI executable served every earlier
lock/builder subprocess while other Cargo builds could replace that path.
Their retained ELF, metadata and actual transaction observations remain evidence
for those exact bytes; continuous CLI provenance is not established by that
late hash. New runs copy an opened compiler executable into the fresh run's
`toolchain/cellc`, use that snapshot for every subprocess, and check its hash
again at completion. On Linux the application hash reads `/proc/self/exe` so a
concurrent build cannot substitute a later executable at the target path.

The separate `--lane operations` experiment exercises three same-shape pool
contention windows, a disjoint-input two-pool control, unsigned re-quotation
after an actual state update, changed funding/fee within the original intent,
same-order fill/cancel conflict, controlled wallet callback failures, an actual
SDK transport timeout and changed inclusion after private-node `truncate`.
The response proxy forwards the original request to the real node, retains its
successful response, then withholds it past the SDK deadline. The observer
follows the same signed original hash after restart. Only the private test driver
rebroadcasts those identical bytes after truncation; no replacement economic
operation or new signature is granted by the observer.

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --lane operations --run-dir target/finance-node/operations-pilot
```

#### Finance Cell index restart

Add `--observe-index true` to the operations command and use a fresh run
directory. The fixture saves its initial snapshot under `cell-index/` with
a writer key in `finance-cell-index.key`. Separate observer processes select
a checkpoint for first inclusion, private-node rollback and reinclusion of
the same signed transaction. They verify the node genesis and preserve
the pool and LP Type Script filters and both reserve Lock Script filters.
The rollback uses the orphan snapshot's undo journal. The test driver then
damages that file so the third process must select the older valid snapshot.
After reinclusion, the fixture compares all live Cells and creation blocks
with a new replay from genesis and writes a checksum export to
`finance-cell-index.checkpoint`. The `finance-cell-index-reorg.json` report
records both inclusions, scope, selected checkpoints and block fetch counts.

#### Pool price history

Add `--observe-history true` to check the constant-product pool's
time-weighted price across the same recovery scenario. The SDK follows the
first committed pool state through the selected block, using canonical
median time. The private node removes the original inclusion and then
includes the same signed transaction in a different block. The SDK checks
the restored revision, rejects the old snapshot under the new tip, and
compares each weighted price with an independent calculation over all
observed reserves. `finance-pool-price-history.json` records the exact
sample coordinates, window endpoints, fork observations and quotes.
It also records the reopened checkpoint at inclusion, rollback and
reinclusion. The fixture compares the recovered samples with clean replay
and measures packed blocks fetched for each recovery. The reported time
window excludes its end instant.

The wallet consumer then prices an exact-input A-for-B swap on the replacement
branch. It supplies a local wall-clock reading and checks the window's age,
the node's time coverage, sample cadence, geometric reserve depth, exact pool
and ordered assets. The value floor rounds up and becomes the minimum credit
in the existing wallet intent. The fixture checks all inputs against the same
tip before signing. `finance-node-report.json` records the committed swap and
the rejected consumer cases. The selected node supplies historical observations,
and the existing pool Scripts validate the transaction.

#### Operations measurements

`whole_operation_samples` start before quote/argument construction and canonical
data/witness encoding, and cover actual live resolution, packing, adapter checks,
signing, submission and inclusion or an intended late rejection. Named C1/C3
samples include funding and unwrap; their nested phase times overlap. These
samples and the recovery experiment have their own pilot/freeze/validation
namespace. The older v2 ceilings and failed observations are retained separately.
Static identity admission uses no indexer, and missing node VM stack/memory or
rejected-RPC cycle totals retain explicit unavailable reasons.

The new frozen namespaces have separate commands:

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --lane complete-c4 \
  --whole-operation-limits examples/ckb-sdk-builder/finance-node-whole-operation-limits.json \
  --run-dir target/finance-node/whole-operation-validation

cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --lane operations \
  --operations-limits examples/ckb-sdk-builder/finance-node-recovery-limits.json \
  --run-dir target/finance-node/recovery-validation
```

`complete-c4` adds genuine fourth-party secp inputs with distinct untyped data
and capacities to C1 and both C3 amount modes. It preserves each financial role
prefix, checks full tail-Cell refunds, preflights the canonical and exchanged
tail layouts, and commits only one. C2 uses distinct third-party tail data at
32 inputs/outputs. C1/C3 also dry-run a correctly signed one-shannon fee-overrun
candidate and require rejection by their actual wrapper. This profile has its
own identities and limits; the old `complete`/v2 pass does not cover it.

The two files pin the exact compiler snapshot, running application, compiled
application sources, locked toolchain/SDK inputs, financial ELFs, profile and
sample occurrence inventory. They describe this recorded local build. A clean
rebuild with different executable bytes must record that identity difference
and obtain an explicit reproduction configuration; silently changing hashes or
ceilings is not acceptance. Such configuration work must retain the original
limits and raw results. The new result is `operations_budget_validation`, with
an explicit namespace `kind`; the historical v2 result remains
`resource_budget_validation`.

### Native CKB pool custody

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane native-pool \
  --run-dir target/finance-node/native-pool
```

The fixture creates a genuine native CKB/token pool with a Type ID and
two authenticated reserve Cells. It executes both swap directions and
both amount modes, adds liquidity, and redeems an LP holding in two
transactions. It then opens a native vault and a token vault and
exercises the same four swap forms funded by claims. The report measures
native reserve principal, occupied and total capacity separately at
each revision. It reports transaction fees and measures the remaining
claim liabilities after the four swaps.
[Pool authoring profile](../finance/README.md#native-ckb-reserve)

### Native pool storage capacity

Run the same pool snapshot lifecycle in both assurance modes, with the same
pinned node and compiler. The fixture submits a native swap between page
creation and expansion. It reconciles owner funding, exact refunds and the
live pool and reserves, then rolls back the closure and reincludes the same
signed refund transaction.

```bash
for mode in developer architect; do
  assurance=()
  if [ "$mode" = architect ]; then assurance=(--artifact-assurance independent); fi
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
    --cellc target/debug/cellc --lane native-pool-storage \
    --run-dir "target/native-storage-$mode" "${assurance[@]}" || exit
done

cargo run --locked -p cellscript-tools -- check-finance-native-storage-assurance \
  target/native-storage-developer target/native-storage-architect --cellc target/debug/cellc
```

The paired check reconstructs the storage and wallet accounting from the
signed transactions and their inputs. It also replays the frozen Developer
bundles and independently verifies the Architect ELF inventory with sources.
[Storage policy and capacity budget](../finance/native-pool-storage/README.md)

### Paired delegated settlement

The `concentrated-delegated-payment` lane deploys the delegated receipt
and preserves the ordinary concentrated pool fixtures. In the final
two-order transaction the beneficiary supplies plain Cells and signs
the exact payment tape. The payer funds the second order from the
first order's output. The node rejects an otherwise signed candidate
with an unpaid balance. The SDK verifies both wallets and reconstructs
the tick index from the confirmed settlement.

```bash
for mode in developer architect; do
  assurance=()
  if [ "$mode" = architect ]; then
    assurance=(--artifact-assurance independent)
  fi
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
    --cellc target/debug/cellc --lane concentrated-delegated-payment \
    --run-dir "target/delegated-settlement-$mode" "${assurance[@]}" || exit
done

cargo run --locked -p cellscript-tools -- check-finance-delegated-settlement-assurance \
  target/delegated-settlement-developer target/delegated-settlement-architect \
  --cellc target/debug/cellc
```

The checker compares the signed candidate, resolved inputs and node
execution in both modes. It reconstructs the two wallets' payments from
the signed bytes, replays the Developer construction and independently
verifies the Architect ELF inventory with source checks.
[Delegated receipt ABI](../finance/concentrated-swap/README.md#pay-the-second-order-from-first-order-proceeds)

### Paired credit forfeiture

Run the two node commands above with `--lane concentrated-credit-forfeiture`
and fresh run directories. Each owner funds an exact-output order and signs
their decision to leave part of the realised output in the pool. The
wallets receive the remaining credits. The node checks the surplus
successor and rejects a signed candidate that tries to forfeit more than
the first order earns.

```bash
cargo run --locked -p cellscript-tools -- check-finance-forfeiture-assurance \
  target/credit-forfeiture-developer target/credit-forfeiture-architect \
  --cellc target/debug/cellc
```

The checker derives each owner's net payout and cost from the signed
terms, the resolved inputs and the two actual reserve flows.
[Forfeiture receipt ABI](../finance/concentrated-swap/README.md#forfeit-earned-credit-to-the-pool-surplus)

### Native pool retirement

The retirement fixtures open a new pool with an immutable retirement
owner. They redeem every public LP share before testing closure. The
two-stage fixture uses three plain funding Cells for the drain and one
for the state deposit refund. The atomic fixture uses the same four
fragments in one transaction. The node rejects premature retirement, a
foreign funding Cell, an inconsistent fee and redirected refunds in
both layouts.

The harness truncates the disposable chain before the drain, checks the
original pool, reserve, minimum-share and funding Cells byte for byte, and
submits the original signed retirement transactions into different
blocks. The checker reconstructs principal, occupied capacity and fees
from the signed bytes and resolved inputs. It replays the frozen
Developer bundles and independently verifies the Architect ELFs for
both designs. It compares pre-fee wallet outcomes and pins the same
node, genesis, application and compiler for the comparison.

```bash
for lane in native-pool-retirement native-pool-atomic-retirement; do
  for mode in developer architect; do
    assurance=()
    if [ "$mode" = architect ]; then
      assurance=(--artifact-assurance independent)
    fi
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
      --cellc target/debug/cellc --lane "$lane" \
      --run-dir "target/$lane-$mode" "${assurance[@]}" || exit
  done
done

cargo run --locked -p cellscript-tools -- check-finance-native-retirement-architectures \
  --staged-developer target/native-pool-retirement-developer \
  --staged-architect target/native-pool-retirement-architect \
  --atomic-developer target/native-pool-atomic-retirement-developer \
  --atomic-architect target/native-pool-atomic-retirement-architect \
  --cellc target/debug/cellc
```

[Two-stage policy](../finance/native-pool-retirement/README.md) ·
[Atomic policy and signed VM fixture](../finance/native-pool-atomic-retirement/README.md)

### Fully backed claim fixture

The `--lane backed-claims` fixture freezes the claim deployment to the
selected network and actual asset, reserve, controller and pool code Cells. It
opens two vaults, deposits real assets and splits a transferable holding.
Two independent wallets then authorize a direct exchange by burning their
respective claims and receiving the other underlying asset in one
transaction. A subsequent redemption refunds the consumed claim Cell's
capacity. Confirmed RPC state is reconciled with the independent custody,
claim and wallet model. The same wallets then fund one constant-product
swap in each direction directly from their respective vaults. The harness
checks the signed execution, pool admission, confirmation, actual reserve
deltas and holder payout for each trade. It also confirms a liquidity
deposit funded by two claims under one holder Lock. The verifier and SDK
check the resulting pool reserves, remaining claim supplies and LP
quantity. The same lane also exercises a native CKB vault through
issuance, transfer, partial redemption and redemption to zero. Its
closing journal compares the actual vault storage, claimed shannons,
third-party payment and returned claim capacity. [Claim package](../finance/claims/README.md)

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane backed-claims \
  --run-dir target/finance-node/backed-claims
```

### Wallet deadlines for orders and signed intents

The `wallet-deadlines` fixture exercises a complete order fill and both
owner-registered and detached swap authorizations. It applies a wallet-owned
cutoff before the signer or sender is invoked. The wallet clock is injected
to exercise the exact inclusive cutoff. The CKB node also advances between
the two admission checks. The original signed candidates retain their exact
genesis HeaderDep and pass node admission after the wallet stops.

A separate relay submits the already-signed order and detached swap as
controls on the disposable chain. The wallet submits neither expired
candidate. Applications can apply this wallet policy again on rebuilt
candidates. Cancellation or revocation of a published authorization still
requires its on-chain nonce transition.

Use the same pinned BIP340 ELF as the signed-intent fixture.

```bash
for mode in developer architect; do
  assurance=()
  if [ "$mode" = architect ]; then
    assurance=(--artifact-assurance independent)
  fi
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
    --cellc target/debug/cellc --lane wallet-deadlines \
    --bip340-elf /path/to/pinned/bip340-verifier.elf \
    --run-dir "target/finance-node/wallet-deadlines-$mode" "${assurance[@]}" || exit
done

cargo run --locked -p cellscript-tools -- check-finance-wallet-deadline-assurance \
  target/finance-node/wallet-deadlines-developer \
  target/finance-node/wallet-deadlines-architect --cellc target/debug/cellc
```

### Atomic exact-output Claim swaps

The `claim-swap-batch` lane compares two sequential trades with one
transaction containing both trades. Two owners use different Claim Types
to buy exact quantities from distinct constant-product pools. Each trade
keeps the unused Claim balance and its original capacity under the holder's
Lock. The pool and custody Scripts verify their existing entry contracts.
The authenticated command uses at most two disjoint pool, vault and Claim
input sets. Both versions use the same initial balances, fees, trade
directions and per-leg spend caps. The atomic version commits both legs
together and pays one transaction fee.

The fixture launches each pool with its first LP allocation in the same
transaction. For the batched trade, a failed second-leg cap or redirected
Claim refund rejects the whole signed candidate. The paired check reproduces
the economics from the signed transactions and their resolved predecessors.
It derives the least gross input by searching the bounded spend domain,
checks both residual Claims and compares the node results across assurance
modes.

```bash
for mode in developer architect; do
  assurance=()
  if [ "$mode" = architect ]; then
    assurance=(--artifact-assurance independent)
  fi
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
    --cellc target/debug/cellc --lane claim-swap-batch \
    --run-dir "target/finance-node/claim-swap-batch-$mode" "${assurance[@]}" || exit
done

cargo run --locked -p cellscript-tools -- check-finance-claim-swap-assurance \
  target/finance-node/claim-swap-batch-developer \
  target/finance-node/claim-swap-batch-architect --cellc target/debug/cellc
```

### Exact-output Claim route through native CKB

Use the `claim-native-route` lane with both admission modes and the
`check-finance-solvency` invocation under [native swaps](#native-claim-and-wallet-swaps).
This fixture has two issuers, two pools and one trading owner. First price
the desired 5,000 units of the destination token. Use the resulting gross
CKB debit as the exact native payout of a backed source Claim. The owner
prefunds the CKB leg with an existing live Cell. Both the new payout
and the reduced wallet principal return to that owner. A separate storage
input pays for the payout's occupied bytes. A sponsor pays the fee.

Each signed transaction binds both swap limits, pool state, roles,
refunds and witness arguments. The sequential control spends separate
funding and the same economic quantities. The atomic transaction consumes
15 real inputs. The independently reconstructed wallet debit must equal
the native payout to the shannon. The two owner funding sets share one
Lock group in the atomic case. Changing the second cap or redirecting
the first Claim refund must reject the entire transaction.

### Mixed Claim and wallet swaps

Use `--lane mixed-claim-swap` in the same two-mode commands and choose
fresh run directories. The same paired assurance command accepts the
mixed lane's Developer and Architect directories.

The atomic Recipe requires the Claim exchange and wallet swap in one
transaction. The sequential comparison builds each as its own Recipe.
Both use named slots to lay out the Cells and fill the existing witnesses.
Each run compares the signed bytes with the original builder before
submission. The paired tool also checks the reported Recipe layout
against the admitted ProtocolBundle in each mode.

One holder buys 301 B with a backed A Claim. A separate holder uses a
wallet B Cell to buy 276 A from a different pool. Both trades cap the
gross input at 550 units. The Claim Type checks the actual payout and
the residual Claim, including its owner and capacity. The second pool
Lock checks a wallet-bound exact-output entry with its own funding
input, both signed asset inputs and both owner-bound outputs. The first
holder also funds the transaction fee.

The SDK checks all twelve leg input coordinates for duplicates and
quotes against each leg's own funding. The paired tool derives both
debits with a separate integer search and reconciles the actual signed
outputs, both reserve pairs, LP supplies and retained owner capacity.
The same Script deployments govern the sequential and atomic plans.

### Native Claim and wallet swaps

Use `--lane native-mixed-claim-swap` with the two node commands above
and fresh run directories. Keep one copied compiler binary for both
assurance modes. Run the paired solvency check on the two directories.

```bash
cargo run --locked -p cellscript-tools -- check-finance-solvency \
  target/finance-node/native-mixed-compiled \
  target/finance-node/native-mixed-independent \
  --cellc /absolute/path/to/copied/cellc \
  --output target/finance-node/native-mixed-solvency.json
```

One holder spends a backed token Claim to receive exactly 10 CKB of
principal. The holder separately funds the payout Cell's occupied
capacity and keeps the remaining Claim and its storage capacity.
A second holder spends wallet CKB to receive exactly 5,000 tokens
from another pool. Both trades sign their gross input caps and exact
outputs. A third wallet pays the network fee and receives its change.

The fixture compares a single transaction with two sequential
transactions. Recipe keeps the Claim exchange in the transaction prefix
and supplies the wallet trade's absolute input and output positions to
its witness encoder. The replay recomputes the least affordable gross
input for each payout and checks both reserves, both holders, Claim
backing and capacity.

### Native Claim close and wallet sweeps

Run the same paired commands with `--lane native-mixed-claim-sweep` and
fresh directories. Pass both directories to `check-finance-solvency`.

The token Claim holds the exact gross debit for the native purchase.
The Claim closes at zero backing, and the original ticket capacity
returns to its holder. Each signer also supplies three already-live
wallet fragments. The SDK groups one native Cell and two Cells of the
same exact token Type into one token output and one native change
output for that signer. Each Recipe sweep names those inputs and both
outputs. The SDK checks the approved OutPoints, exact outputs and
minimum balances before signing. A separate sponsor pays the fee.

The staged path commits both trades and then sweeps the separately
funded fragments. The atomic path performs all operations in one
transaction. Payouts and capacity refunds occupy their required Script
positions in both paths.

### Recover a native sweep after a competing trade

Run the two assurance modes with `--lane native-mixed-sweep-recovery`
and fresh run directories. Pass both directories to
`check-finance-solvency` with the compiler used for both runs.

The SDK drafts the atomic close and sweep against live Cells. A separately
funded trade then replaces the wallet pool's state Cell and both reserve
Cells. The stale draft is retired before signing. The SDK quotes the
same token payout against the replacement pool Cells under the original
8 CKB wallet cap. A second quote capped at the original debit must fail
at the higher price. The successful rebuild preserves the same Claim,
wallet funding, recipients, sweep inputs and outputs, and fee sponsor
input. The SDK checks the approved draft against the current tip and
live Cells immediately before signing.

A matching competing trade also updates the staged wallet pool so both
settlement paths start with the repriced reserves. Archive replay binds
the unsigned draft and the signed rebuild to the actual pool replacement
and recomputes both prices independently.

### Atomic Claim-funded concentrated swaps

Use `--lane concentrated-claim-batch` in the two-mode commands above.
Use distinct run directories for the Developer and Architect runs. Pass
both directories to `check-finance-claim-swap-assurance`.

The fixture creates two concentrated pools and two vaults with 600 units
of backing each. Distinct Claim holders sign opposite-direction exact-input
orders with a maximum debit of 100 units per trade. Each order crosses an
authenticated tick. A third wallet funds capacity and the network fee.
Recipe places the redemption, pool successor and output-only receipt
for each order. The existing range encoder uses the layout's coordinates
to place both receipt witnesses and both trailing proofs.
The node checks a signed redirected payout before admitting the valid
batch. The second Claim at `Inputs[6].Type` and the corresponding receipt
at `Outputs[15].Type` each enforce the destination. The checker binds the
first rejecting group to its deployed code hash and exit 47. It also
checks that only the second payout Lock and signing Locks differ.
The paired tool reads the signed predecessor and output Cells,
reconciles both vaults and reserve pairs, and compares actual node evidence
across assurance modes.

### Governed concentrated fees

Use `--lane concentrated-governed-fees` in two fresh run directories
with the Developer default and the Architect's `--artifact-assurance independent`.
Compare the directories with `check-finance-fee-assurance` and the exact
`cellc` binary used by both runs.

A governor opens a fee policy under a standard signing Lock. A trader
opens a pool that binds it, funds two positions, and signs a cross-tick
trade. The governor then updates the schedule. The next two trades
exercise the scoped exact-output rate and updated base rate. The node
checks candidates with a changed governor, stale signed revision and
missing policy dependency. The paired tool reconciles actual LP fees,
asset movements, effective rates and tick roots from the signed Cells
and witnesses.

The SDK discovers the policy by the Type committed in the pool and
reads its current rates from the live Cell. Both the fee policy and tick
history use the same confirmed tip. A governor update replaces the
quoted policy OutPoint, and the next trade observes the successor before
signing. Bounded route discovery selects the standalone governed leg and
passes the exact order and policy revision to the builder. The builder
checks the debit, credit, protocol fee and successor against the
settlement proof before signing. The paired tool reconciles reported
route amounts, policy OutPoints, applied rate and protocol accrual with
the signed transaction.

### Concentrated protocol treasury

Run `--lane concentrated-protocol-treasury` in fresh Developer and
Architect run directories and compare them with the same
`check-finance-fee-assurance` command. Both profiles sign the same
bounded swaps and collections. The paired check resolves the exact
treasury policy, reads the actual protocol and LP accounting and
reconciles both beneficiary payouts from consumed and created Cells.

The fixture accrues both assets to one authorized beneficiary.
It performs a partial and final collection, including a check that
fee governance alone gives no spending authority. The node rejects
a redirected payout and collection beyond the outstanding balance.

Run `--lane concentrated-independent-treasury` to execute the same
governance, quotes and collections with a dedicated vault. Each lane accepts
the Developer default or Architect `--artifact-assurance independent`.
Use the same pinned node and fresh directories for all four runs. Build
`finance_node` and `cellc` from the same checkout. The example compiles the
ELFs with its linked CellScript library, and the paired checker uses the
`cellc` binary to reproduce the frozen-source builds. Pass the four run
directories to the comparison command.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-concentrated-custody \
  target/in-pool-developer target/in-pool-architect \
  target/independent-developer target/independent-architect \
  --cellc target/debug/cellc \
  --solvency-output target/concentrated-custody-solvency.json
```

The command qualifies each assurance pair and compares signed fee rates,
wallet limits, payouts, principal, liquidity, LP inventory and fee growth.
Its solvency replay resolves each input against its signed predecessor and
checks the physical backing of pool, treasury and Claim balances. It compares
wallet balances, Position accounts, fee liabilities and Claim holders after
each committed operation. The optional JSON report includes both ledgers and
their matched balances. The comparison also reports cycles, signed bytes,
witness bytes and Cell counts for genesis, swaps and collections. See the [vault package](../finance/concentrated-fee-vault/README.md).

### Concentrated protocol fee Claims

Run `--lane concentrated-protocol-claims` and
`--lane concentrated-independent-claims` in fresh directories under both
the Developer default and Architect `--artifact-assurance independent`.
Pass the four directories, in that order by custody and assurance, to
`compare-finance-concentrated-custody` as shown above.

Both lanes open two empty vaults for the exact pool assets. They collect
`[1, 1]` in Claims and then collect each remaining asset separately,
`[1, 0]` and `[0, 3]`. Every collection
moves the same amounts out of the original reserves and into the receiving
Claim reserves and mints tickets to the signing policy beneficiary. The
node rejects a diverted ticket, collection by the governor and a request
above the available balance. Five redemptions exercise a retained ticket,
return its capacity on complete redemption and leave both vaults at zero.

The comparison reconstructs the signed Claim openings, mints, reserve
siblings and redemptions independently from both run summaries. It checks
the same Claim ELF in each custody model and compares the ordinary pool and
LP economics and the resulting wallet payments. Developer evidence comes
from frozen-source replay. Architect evidence adds independent admission
for each exact deployed ELF.

### Concentrated extension fee settlement

Use the same pinned node and CellScript binary for four fresh runs.
Run both `--lane concentrated-extension-type` and
`--lane concentrated-extension-child` with the Developer default and with
Architect `--artifact-assurance independent`. Qualify and compare the runs
with their exact compiler.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-concentrated-extension \
  target/extension-type-developer target/extension-type-architect \
  target/extension-child-developer target/extension-child-architect \
  --cellc target/debug/cellc
```

Both routes prefund the extension with the same real assets, execute both
directions and amount modes, and sign the same limits. They exercise separate
charges, prefunded rebates and a canonical zero, then withdraw the extension
balances and collect protocol fees under the independently declared beneficiary.
The comparison checks actual signed Cells and witness amounts, reconciles the
LP and protocol balances, and reports cycles and signed bytes.

The single-swap builder selects the route using the live extension vault
and its sibling reserves at the pool's quoted tip. It verifies the
selected CellDeps and checks custody freshness before signing. The paired
tool recovers the exact extension executable coordinates from deployment
transactions and reconciles the route's upfront cap, debit, rebate and
vault balances against the signed transaction.

[Application contract and signed layouts](../finance/concentrated-extension/README.md)

For a second comparison with Claim funding, use the same four-run procedure
with `--lane concentrated-claim-extension-type` and
`--lane concentrated-claim-extension-child`. Both deployments use the same
signed orders and check the Claim ticket successor, its actual backing
reserve and the separately paid rebate. The same comparison command accepts
the four Claim-funded run directories.

Use `--lane concentrated-extension-pair-type` and
`--lane concentrated-extension-pair-child` in the same comparison command
for signed two-owner batches. The fixture uses opposite directions in its
first batch and repeats the same sold asset in the second batch. The
second batch checks that an earlier charge backs the subsequent rebate
and rejects placing that rebate before the charge. The comparison reconciles
both wallets, the live pool and vault reserves, and the LP and protocol
liabilities.

Both batch builders quote from live pool, policy, vault and funding Cells.
The quote authenticates the current executable and child binding,
provides the input order and proof, and checks those observations again
before signing. The paired tool reconstructs the vault balance after the
first signed command as well as the final reserve movements.


Use `--lane concentrated-mixed-extension-type` and
`--lane concentrated-mixed-extension-child` with the same comparison
command for ordered Claim and wallet settlement. One batch places the
wallet order first and redeems the Claim ticket in full. The other
places the Claim order first, retains part of its backing and uses its
charge to fund a later wallet rebate. The comparison replays the signed
Claim debit, the separate Claim payout and rebate, and the physical
pool and extension reserve successors.

### Concentrated funded genesis

This lane compares one signed creation-and-provision transaction with two
signed transactions for an empty pool and its first provision. Both use the
same fixed-fee deployment, owner, starting balances, range and contribution
limits. The report checks the live asset refunds, Position and reconstructed
tick leaves at the same chain tip.

```bash
run_root="target/finance-node/funded-genesis"
mkdir -p "$run_root/toolchain"
cp /absolute/path/to/cellc "$run_root/toolchain/cellc"
for assurance in compiled independent; do
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /absolute/path/to/pinned-ckb-source \
    --ckb-bin /absolute/path/to/pinned-ckb \
    --cellc "$run_root/toolchain/cellc" \
    --lane concentrated-funded-genesis --artifact-assurance "$assurance" \
    --run-dir "$run_root/$assurance"
done
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-solvency "$run_root/compiled" "$run_root/independent" \
  --cellc "$run_root/toolchain/cellc" --output "$run_root/solvency.json"
```

[Funded genesis transaction and Script checks](../finance/concentrated-pool/README.md#funded-genesis)

### Concentrated pool node fixture

Run `--lane concentrated-ordered-batch` to exercise four signing
wallets, three curve trades, three payments, a forfeiture and an active
liquidity donation in one pool update. Run once with Developer defaults
and once with `--artifact-assurance independent`, then qualify the pair.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-delegated-settlement-assurance \
  target/ordered-batch-developer target/ordered-batch-architect \
  --cellc target/debug/cellc
```

The comparison reconciles the signed opening and closing balances,
checks each intermediate wallet and reserve posting, and verifies the
same live transaction under both assurance modes. The node also admits a
signed single-operation candidate on the same predecessor and rejects
the zero- and nine-operation candidates at the receipt Type.

Run `--lane concentrated-multi-batch` for partitioned curve verification
and `--lane concentrated-multi-batch-replay` for complete curve replay
by each receipt. Each lane runs the same four-wallet, two-pool fixture
using three assets. Run each lane with Developer defaults and with
`--artifact-assurance independent`. The comparison decodes the signed
tape and follows both pool predecessors and all wallet postings.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-ordered-batch-architectures \
  target/multi-batch-developer target/multi-batch-architect \
  target/multi-batch-replay-developer target/multi-batch-replay-architect \
  --cellc target/debug/cellc
```

Use `--lane concentrated-multi-claim-batch` and
`--lane concentrated-multi-claim-batch-replay` with the same
comparison command for settlement with Claim redemption. A wallet
starts without underlying assets. It spends an A Claim in full and
partially redeems a B Claim. Its B payment uses both the earlier
swap proceeds and the Claim redemption. The comparison follows
both live vaults, reconstructs the debit at each row and reconciles
the residual ticket and capacity refund with the actual successors.
Recipe derives that payment's dependencies from the quoted wallet
postings. It orders the signed rows and their proofs and uses the same
Cell layout for both receipt architectures.

Use `--lane concentrated-multi-position-batch` and
`--lane concentrated-multi-position-batch-replay` to add Position funding.
The fixture withdraws liquidity before a swap, re-adds liquidity afterward
and funds a second owner's Position. Its comparison follows the actual
Position predecessors, checks the funding order and reconciles the final
Position balances with the wallet, Claim and reserve postings.

The multi-pool lanes derive their quotes from live Cells. The wallet and
Claim examples exercise a tip advance. In the Position example, a
separately funded donor replaces the first pool state and both reserve
Cells after the quote. The SDK rebuilds the original commands with the
same wallets, Claims, Positions, fee input and deployed executables.
It rejects the earlier transcript against the rebuilt plan before
signing. The paired checker binds both quotes to the signed predecessors
and derives the fee growth and first Position accrual from the donation.

The Position lanes discover both pools from their two admitted keys and
deployed Type code. The catalog recovers each genesis OutPoint and both
live reserves. The node rewinds the first donation and re-includes the
same signed bytes on a replacement branch. At each observed tip, the SDK
compares a full origin scan with reuse from the preceding catalog and
records the origin block reads. It also compares the final quote with
explicitly supplied origins before signing. The archive checker binds
the creation and predecessor transactions, both branch coordinates and
the reported block counts. [Reorganization results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#catalog-origin-reuse-across-a-chain-reorganization)

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane concentrated-pool \
  --run-dir target/finance-node/concentrated-pool
```

Use a fresh run directory. The tracked CKB acceptance pin governs the node
checkout and executable. The fixture compiles exact deployments against the
private chain's genesis hash, then exercises four asset issuances, two
permissionless pool creations and two independently funded donations.
`finance-node-report.json` records signed transaction bytes and node
inclusion, artifact and CellDep identities, and the live index comparison
for both pool states. From each live successor the SDK reads the committed
tick root, price, tick and active liquidity using the generated Cell layout.
It constructs directional exhaustion paths and attempts both quote modes
in both directions. Each quote stops at zero active liquidity after the
idle donation. The fixture reconstructs both pools' price histories at
the initial inclusion, after rolling back to their creation states, and
after re-including both original signed donations on a replacement branch.
The report's `concentrated_pools.price_history` object records the revision,
root, OutPoint, block and median time of each observation. The oracle query
returns `NoLiquidity` for each observed window across the idle states.
After reinclusion the fixture opens an owner-bound position on the first
pool using the generated pool and position witnesses. It then submits
an active donation and reconciles the committed growth counters, reserve
Cells and still-live position. A signed transaction settles the
position's fees from two boundary openings and checks the continuing
position, custody reserves and owner asset outputs against the SDK quote.
The fixture then increases the position from 7,000 to 9,000 units,
decreases it to 6,000, withdraws all its liquidity and reopens the same
position at 4,000. The SDK authenticates each two-boundary update and
checks every resulting pool, reserve and position Cell after inclusion.
It then funds a second owner, opens a separate position at the same range
after an initial donation and settles both owners' independent fees after
another donation. It funds further fees, transfers the original position
to the other owner and verifies that the recipient can withdraw principal
and collect those fees before closing. Transfer and closure use the
generated Position entry witness and the SDK's single-action transaction
path. Both preserve the live pool and reserve Cells. Closure refunds
the position's entire capacity to the recipient.

The same fixture polls two independent Position watchers and one shared
subscription index at identical confirmed tips. The `position_subscriptions`
report records the subscriber IDs and block fetch counts when both
positions are open, after one owner's partial fee collection, after both
collect, after closure and after unsubscribe. The fixture compares the
previous and current Cell records against the independent watchers and
checks the live OutPoints against the actual transaction outputs.
[Subscription API](../finance_client/README.md#subscribe-to-concentrated-positions)

The fixture then commits a wallet-funded exact-input swap that reaches the
upper boundary and leaves zero active liquidity. An exact-output swap in
the opposite direction crosses back into the funded range. It checks
the pool, reserve, receipt and wallet outputs against the SDK-built Cells
and spends each receipt to recover its capacity. The swap transaction and
witness limits are 7,500 and 4,608 bytes with the same 5,000,000-cycle
ceiling. [Swap package](../finance/concentrated-swap/README.md)
The SDK rebuilds the complete tick index from confirmed blocks in
four-block windows before the first swap. It automatically selects a
disk checkpoint before the second. After the second swap, the fixture
recovers from a newer file that skipped the spend and from a truncated
file. It rolls back to the previous root, skips the replaced branch's
checkpoint, and verifies that re-including the same signed transaction
recovers the same new root and state OutPoint. The reusable local cache
is under `tick-checkpoints/` in the run directory.
The direct route quote uses the same confirmed pool predecessor and tick root
as the proof builder. Both swaps reconcile their input and output amounts
with the signed settlement.

The batch example funds another pool for the same two assets at a different
fee. One wallet supplies both inputs and receives both payouts and refunds
in a single transaction. The fixture checks each pool successor and
reconciles the wallet's closing balance per asset. It applies limits of
5,000,000 cycles, 12,288 transaction bytes and 6,144 witness bytes to the batch.

The fixture also settles two ordered swaps and three donations in one of
those pools. The wallet starts with zero A and uses the first swap's A
proceeds for both the intervening donation and the second swap. The
fixture checks the amounts, fee growth at the active ranges, one pool
revision increment and the closing wallet, then rebuilds the final tick
root from confirmed blocks. This case is bounded at 5,000,000 cycles,
12,288 transaction bytes and 8,192 witness bytes.
The same pool then executes a swap followed by a deposit and a withdrawal
followed by a swap and redeposit. Both use the authenticated position and
continuing reserves. A final pair of ordered swaps uses two independent
wallets and a separate fee payer. The fixture reconstructs the final tick
root and checks each wallet's actual outputs after commitment. The
three-signer transaction uses limits of 9,000,000 cycles, 12,288
transaction bytes and 8,192 witness bytes.

The four initial pool transactions each have a fixed ceiling
of 5,000,000 cycles, 4,096 serialized bytes and 512 witness bytes. The
pool and position ELF ceilings are 128 and 104 KiB. Fee settlement uses
transaction and witness ceilings of 4,352 and 1,280 bytes. Liquidity
changes use 4,608 and 1,536 bytes. The pool package defines the admitted
lifecycle. Standalone transfer and closure are bounded at 1,900,000 cycles,
1,800 transaction bytes and 256 witness bytes in the fixture.
[Pool package](../finance/concentrated-pool/README.md#pinned-private-node-execution)

The two-Position fixture polls through a closure, rolls the node back to
the live predecessor and then re-includes the original signed closure.
Both subscribers receive the rollback, including the owner whose Position
stayed live. The fixture compares each shared notification with a separate
watcher and records the exact OutPoints, creation blocks and branch point.
The replacement block spends the restored Position and creates the same
capacity refund.

#### Comparing the range receipt Types

Select `concentrated-pool` for the two receipt Types and
`concentrated-unified` for one receipt Type. For integration acceptance,
run each with the Developer default and explicit Architect admission.
Use the same pinned node, compiler, SDK and fixture profile and a fresh
directory for each run.

```bash
for lane in concentrated-pool concentrated-unified; do
  for mode in developer architect; do
    assurance=()
    if [ "$mode" = architect ]; then
      assurance=(--artifact-assurance independent)
    fi
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
      --cellc target/debug/cellc --lane "$lane" \
      --run-dir "target/finance-node/$lane-$mode" "${assurance[@]}" || exit
  done
done
```

Within each receipt architecture, require identical ELFs and signed
transactions across the assurance modes. Each architecture commits
its own code hashes and reconstructs its own confirmed tick roots.
Across the two architectures, compare stage amounts, final
balances, authenticated ticks, cycles, serialized bytes and signed witness
bytes for `concentrated-swap-reinvest` and
`concentrated-withdraw-swap-reinvest` in the reports.
[Artifact assurance acceptance](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#integration-acceptance-criteria)

Check automatic tick and price history recovery, historical swap limits
and the committed Position fee quotes after both runs finish.
The wallet checks one price window for its B-for-A exact-input swap and
another for the A-for-B exact-output swap. It rejects a stricter historical
limit before signing and signs the receipt with the admitted floor or cap.
The paired check recalculates both limits, reads the signed receipt data
and verifies the checkpoint recovery evidence. The historical comparison
uses the selected node's confirmed median times.
The fee fixture covers
a one-sided partial payout, the rebuilt remainder, a second owner at the
same ticks and a retired Position after transfer. It checks the quoted
predecessors and confirmed successors for each collection.

```bash
for lane in concentrated-pool concentrated-unified; do
  cargo run --locked -p cellscript-tools -- check-finance-tick-recovery \
    "target/finance-node/$lane-developer" "target/finance-node/$lane-architect" \
    --cellc target/debug/cellc --require-position-fee-quotes --require-price-checkpoints || exit
done
```

#### Authenticated price observation pages

The observation fixture publishes four consecutive observations using
both the co-spend and read-only artifacts. At each revision it first
publishes against the live pool CellDep and then co-spends that exact
cell in a signed donation. It also commits a pool transition without
either page and checks that both reject an append across the gap.
The node rejects a substituted creation header and changed integral
through each page Type and rejects a repeated read of the same revision.
The fixture mines its normal templates at a fixed one-second interval
so actual HeaderDeps and signed transactions are reproducible within
each assurance pair.

An external price-gated CKB escrow consumes the windows from both
publishers. The fixture releases capacity to its configured beneficiary
and refunds a separate escrow after the pool advances beyond the page's
accepted revision lag. The SDK checks age against the selected tip.
The on-chain consumer checks lag against the live pool and verifies the
refund's absolute-block `since`.
[Escrow contract and trust assumptions](../finance/price-gated-escrow/README.md)

```bash
for lane in concentrated-observation-split concentrated-observation-unified; do
  for mode in developer architect; do
    assurance=()
    if [ "$mode" = architect ]; then
      assurance=(--artifact-assurance independent)
    fi
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
      --cellc target/debug/cellc --lane "$lane" \
      --run-dir "target/finance-node/$lane-$mode" "${assurance[@]}" || exit
  done
done

cargo run --locked -p cellscript-tools -- check-finance-observation-assurance \
  --split-developer target/finance-node/concentrated-observation-split-developer \
  --split-architect target/finance-node/concentrated-observation-split-architect \
  --unified-developer target/finance-node/concentrated-observation-unified-developer \
  --unified-architect target/finance-node/concentrated-observation-unified-architect \
  --cellc target/debug/cellc
```

The check requires identical signed transactions, fees, cycles, and Cell
data within each assurance pair. It replays the Developer ProtocolBundles
from frozen source and independently verifies the Architect artifact
inventory with source verification. The publication comparison also
checks that the two page Types read the same pool predecessor and
produce identical Page data. The receipt-architecture comparison uses
the same observed revision, price, tick, liquidity and elapsed interval
in both deployments. Each deployment has its own Script and Cell identities.

### Atomic split routes

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane split-route \
  --run-dir target/finance-node/split-route
```

Use a fresh run directory. The fixture creates two constant-product pools
for one asset pair. A bounded block replay locates the current pool state
and both reserves for each admitted deployment. The reader decodes the
state using compiler-emitted fixed Cell layout metadata and checks the
configured Script identities and corresponding reserve data. The fixture
then issues a third asset and adds pools for a two-hop route beside one of
the direct pools. The route search considers 127 allocations. Generated witnesses
invoke the existing composed-swap entry for every pool. The holder's
standard signature binds the final wallet outputs. The checked
ProtocolBundle resolves every Script group and CellDep against the node.
Before submitting, the fixture checks aggregate cycles, signed transaction
bytes, witness bytes, occupied output capacity and the single network fee.
After inclusion it checks all continuing pools and the holder's balances
and marks the prior quote stale. For the two-hop path, the intermediate
asset moves between reserves with equal amounts. The transaction consumes
and creates no intermediate asset in the trader's wallet.

The stale exact-output case prepares a quote, then sends a competing swap
from a second wallet. The original quote becomes stale at the same tip
because the transaction pool already uses one of its inputs. The builder
refuses the old quote before spending any wallet funding. After the
competing swap commits, discovery replays the new blocks from its saved
index to find the live successor. It requotes with the same input cap and
output requirement and checks the rebuilt candidate's full input bytes
again before signing. The `cell_index_recovery` field records the prior
checkpoint, selected tip and block fetch count.

The four-pool case compares one two-hop path with two pool-disjoint two-hop
paths. Both signed candidates use the same observed market, trader and
amount limits. The node preflights the single-path candidate and the SDK
submits the split. A later transaction commits a separate single-path quote.
All use the same route-to-transaction builder. The trader's intermediate
Cell stays live with its original balance. Use `--artifact-assurance
independent` and a fresh run directory to collect the Architect evidence
for the same lane.

The two-pool ceiling is 10,000,000 cycles, 8,192 transaction bytes, 768
witness bytes and 240,000,000,000 shannons of occupied output capacity.
The three-pool ceiling is 14,000,000 cycles, 12,288 transaction bytes, 1,024
witness bytes and 340,000,000,000 occupied shannons. The four-pool ceiling
is 18,000,000 cycles, 16,384 transaction bytes, 1,280 witness bytes and
440,000,000,000 occupied shannons. The fee for each
transaction is 100,000,000 shannons. The fixture uses a zero
token-to-network-fee conversion for its sample assets. The SDK accepts a
caller-supplied conversion for ranking. The
[client documentation](../finance_client/README.md) describes the bounded
search.

### Mixed constant-product and concentrated routes

Run the finance node with `--lane mixed-pool-route` and a fresh run
directory. The `mixed-pool-route-unified` lane selects the unified
concentrated deployment. The Developer runner defaults to locked-source
admission. Add `--artifact-assurance independent` to check the Architect
products with the same node and compiler.

Qualify the four run directories using the compiler recorded in their
reports.

```bash
cargo run --locked -p cellscript-tools -- check-finance-route-assurance \
  --split-developer /path/to/mixed-split-developer --split-architect /path/to/mixed-split-architect \
  --unified-developer /path/to/mixed-unified-developer --unified-architect /path/to/mixed-unified-architect \
  --cellc /path/to/run-cellc
```

The check requires matching signed transactions and node measurements
within each deployment, including the rejection before signing. It
compares wallet and pool state across deployments, replays each
Developer route from frozen source, and verifies each Architect ELF
with its independent sidecars and sources.

The fixture builds a single two-leg route across a constant-product pool
and a concentrated pool in both directions and amount modes. It reads the
pool and reserve predecessors from the pinned node and rebuilds the
concentrated tick index from confirmed history. The trader supplies a live
intermediate asset Cell. The concentrated receipt checks its own gross
funding and payout. The complete transaction returns the original
intermediate balance to the holder. The transaction builder refuses the
unfunded route before signing and accepts the routed trade through the
public ProtocolBundle, standard SDK signing and pinned-node preflight.

The mixed trade's bounds are 12,000,000 cycles, 12,288 transaction bytes,
4,096 witness bytes and 500,000,000,000 shannons of occupied output
capacity. The transaction fee is 100,000,000 shannons.

### Split paths through constant-product and concentrated pools

Use `--lane mixed-pool-split-route` for two pool-disjoint paths. Each path
uses one constant-product pool and one concentrated pool. The
`mixed-pool-split-route-unified` lane uses the unified receipt deployment.
Run each lane in its own directory in Developer mode and again with
`--artifact-assurance independent`. Pass those four directories to
`check-finance-route-assurance` using the same arguments as for the single
route.

The planner quotes all four pool predecessors against one confirmed tip.
It searches a bounded set of disjoint paths and amount partitions, and
records the best single-path quote for the same trade and snapshot. The
builder assigns a distinct live wallet funding Cell to each concentrated
receipt. The fixture rejects a portfolio containing enough intermediate
value in one Cell when the two receipts need separate inputs. One signed
transaction settles all four pools and returns the initial intermediate
wallet balance.

The split trade's bounds are 22,000,000 cycles, 24,576 transaction bytes,
8,192 witness bytes and 1,000,000,000,000 shannons of occupied output
capacity. Both paths share the 100,000,000-shannon transaction fee.

### Fixed pool fee tiers

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane fee-tiers \
  --run-dir target/finance-node/fee-tiers
```

The fixture creates constant-product pools at 0, 30 and 1,000 basis points
with the same opening reserves. It reads each fee from the actual pool state
before testing both directions and both amount modes through the existing
Scripts. An independent search of the reserve product inequality determines
the greatest output for a given input and the least input for a required output.
The SDK rejects caps one unit below that minimum before building a transaction.

The signed transaction receipts include the fee numerator in pricing units,
the gross reserve credit, the paid output, any unused input cap and any
whole output units retained by exact-output rounding. They reconcile the
reserve and wallet Cells after inclusion. The pool retains the gross input
in reserves, with the CKB transaction fee charged separately. These fixtures
use fixed fees and establish balances only for the admitted pool and wallet
roles.

The lane then quotes the same pair across all three pools using live state.
It signs the selected two-pool split and checks that the remaining pool's
predecessor is still live after settlement.

### Governed protocol fees on the pinned node

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned-ckb-binary \
  --cellc target/debug/cellc --lane fee-treasury \
  --run-dir target/finance-node/fee-treasury
```

The lane creates two CKB/token pools on one disposable node and binds the
governed fee and treasury artifacts using the offline deployment builder's
configuration. The child and State Type routes use identical pool balances,
governor and beneficiary roles, fee rates, trade limits and LP operations.
Each executes a signed rate update, both swap directions in both amount
modes, an LP deposit and two redemptions, and partial and final collection.
It checks the committed reserve, wallet and vault Cells through `get_live_cell`.
It also reads the original pool and FeeState OutPoints after each collection.
The collection builder uses the live protocol balance from the fee claim
index and rechecks it before signing. Each receipt records the indexed
predecessor, payout and indexed successor. The SDK rejects a wrong claimant
or an overdraw before building a signed collection.

Repeat the command with `--artifact-assurance independent` and a separate
run directory. Pass both directories to `check-finance-fee-assurance`
with `--require-live-claims` to check the indexed vault provenance and
both payments under the paired acceptance rules.

Signed negative candidates reach the actual verifiers during dry runs. The
checks cover an otherwise valid swap priced at an unauthorized rate, a
beneficiary attempting to update the rate, a governor attempting to collect,
and a one-shannon error in native backing or payout.
The node report captures signed transaction bytes, verifier identities,
preflight cycles, block inclusion, and the matching final effects for both
routes. [Protocol fee rules](../finance/protocol-fees/README.md)

### Extension charges and rebates on the pinned node

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned-ckb-binary \
  --cellc target/debug/cellc --lane fee-extension \
  --run-dir target/finance-node/fee-extension-developer
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned-ckb-binary \
  --cellc target/debug/cellc --lane fee-extension --artifact-assurance independent \
  --run-dir target/finance-node/fee-extension-architect
cargo run --locked -p cellscript-tools -- check-finance-fee-assurance \
  target/finance-node/fee-extension-developer target/finance-node/fee-extension-architect \
  --cellc target/debug/cellc --require-live-claims
```

The paired check compares signed bytes, fees, cycles, committed effects and
verifier rejection results. It replays Developer ProtocolBundles from frozen
sources and independently verifies every Architect ELF with its source files.

Both fee routes deploy the same extension state and vault artifacts and
give the extension authority its own wallet. Each route prefunds both vaults,
then settles native and token charges and rebates across both swap directions
and amount modes. A fifth swap exercises a signed zero adjustment. The
fixture also opens and fully redeems an LP holding while the extension and
protocol vaults retain their original OutPoints. The extension authority
withdraws only its own liability. The node reads back the unchanged pool,
FeeState and protocol vault OutPoints after that withdrawal.
The extension adjustment quote checks the current vault balance and its
admitted limits. The indexed withdrawal checks the owner and both siblings
and verifies that the protocol claim retains its own balance and OutPoints.

Signed dry runs reach the deployed scripts with a wrong approval Lock, a
one-shannon vault deficit, a debit one unit above the signed cap, a reused
receipt and a withdrawal authorized by the protocol beneficiary. The report
records the rejecting verifier and reconciles actual reserves, liabilities,
wallet proceeds and occupied capacity for the confirmed transactions.
[Extension rules](../finance/extension-fees/README.md)

### Alternate-curve inventory settlement

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned-ckb-binary \
  --cellc target/debug/cellc --lane inventory-settlement \
  --run-dir target/finance-node/inventory-settlement
```

Use a fresh run directory and the pinned sibling Rust SDK checkout at
`v5.1.0`. The direct, child and receipt Type routes use the same controller
template, participant roles and amount-limit checks as the signed VM fixture.
The lane initializes a separate pool for each route, then builds each new
trade from the prior confirmed inventory book and sibling vaults. The
upstream SDK signs the trader and extension authority independently.
The report records the signed bytes, code Cells, pool admission and
confirmation, and the balances read from the live successor Cells.
It also records the confirmed quote tip, exact configuration and rebate
vault, authority input and executable dependencies. The fixture rejects
out-of-cap charges, a rebate without sufficient backing, and a quote
whose book has been spent.

Run the fixture again in a fresh directory with
`--artifact-assurance independent`. Use the same pinned compiler for both
runs and for the paired check.

```bash
cargo run --locked -p cellscript-tools -- check-finance-inventory-assurance \
  target/finance-node/inventory-settlement target/finance-node/inventory-architect \
  --cellc target/debug/cellc
```

The check replays the Developer quotes from frozen source and verifies
each Architect ELF independently against its source. It compares the
actual settlement across direct, child and receipt delivery.
[Inventory settlement contract](../finance/inventory-settlement/README.md)

Use `--lane inventory-liquidity` and a fresh `--run-dir` for the opt-in
owner-funded lifecycle. Each deployment commits a swap, a charged stock
increase, a rebated stock removal, a donation, two extension withdrawals
and a reverse swap using the resized book. The original trader and the
extension authority have separate asset wallets and funding Cells.
[Liquidity and extension contract](../finance/inventory-settlement/README.md#owner-funded-liquidity-and-extension-collection)

### Native CKB and token settlement

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane native-settlement \
  --run-dir target/finance-node/native-settlement
```

Use a fresh run directory. This fixture deploys the existing token Type
and two owner wallets. It spends an untyped, provider-owned CKB inventory
Cell and two token Cells. The trader uses fragmented CKB funding and pays
the network fee. The two upstream secp Locks and the token Type run in
every mixed settlement. Four signed swaps cover both amount modes and
both native asset directions. The SDK builds the outputs from the quoted
principal, preserves the provider's reserve storage deposit, and reconciles
the actual node outputs and both wallets' capacity deltas.

A signed candidate with one shannon missing from the token output is
rejected by the SDK and the node. Two further transactions expand and
contract the CKB inventory Cell's data. The same owner funds and recovers
the 32 CKB storage difference, and each transaction pays its own fee.
The transaction costs and per-Lock capacity deltas are retained in
`finance-node-report.json`. The mixed settlement and storage operations
are bounded by 5,000,000 cycles, 4,096 transaction bytes and 512 witness
bytes. Wallet signatures authorize this fixture. Native pool custody,
claim redemption and LP issuance require their own protocol paths.
[CKB transaction and capacity rules](https://github.com/nervosnetwork/rfcs/blob/master/rfcs/0022-transaction-structure/0022-transaction-structure.md)

### Prefunded atomic liquidity migration

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane liquidity-migration \
  --run-dir target/finance-node/liquidity-migration
```

Use a fresh run directory. The two-pool case burns shares in the source
pool and mints shares in the destination in one signed transaction. The
three-pool case also rebalances through an independent pool. The SDK
reuses existing withdrawal and deposit builders, sets the generated
witness coordinates and resolves every exact Script and CellDep in the
checked ProtocolBundle. The deposit and swap draw from existing wallet
Cells. The holder receives the withdrawal and swap proceeds, along with
deposit funding change. Each involved pool has one live predecessor and
one successor.

The SDK checks the wallet's net token changes, old share remainder and new
shares against the ordered migration quote. It also reads and compares all
continuing pools and reserves. The node rejects a signed candidate with a
destination share credit one unit below the required amount. The complete signed transaction is bounded
by 15,000,000 cycles, 12,288 transaction bytes, 1,024 witness bytes and
600,000,000,000 occupied output shannons. It pays one 100,000,000-shannon
network fee.

### Same-pool atomic liquidity migration

The same `liquidity-migration` lane also runs three repeated-pool cases.
The wallet spends one LP input and a fee Cell with one authenticated pool
predecessor. It withdraws liquidity, either skips the rebalance or trades
in the signed direction, and redeposits from the resulting balances.
The pool creates one final successor and the owner receives the exact LP
and token remainders. There are no prefunded token inputs.

A signed output commits to the exact plan witness. A different branch,
unknown branch, failed selected swap, insufficient LP credit or excessive
fee rejects. When a competing swap spends the pool, the SDK requotes the
same committed plan and the wallet signs the reconstructed transaction.
The repeated-pool fixture bounds each final transaction to 9,000,000 cycles,
4,096 bytes and 768 witness bytes.
[Signed plan format and transaction layout](../finance/README.md#same-pool-liquidity-migration)

### Migration with a destination-pool rebalance

The `liquidity-migration` lane also withdraws from a source pool and
reuses the proceeds for a swap and deposit at a single distinct
destination. It tests both swap directions and explicit skip with reversed
asset order at the destination. The final transaction burns the
holder's remaining source shares and refunds that Cell's capacity.
Each candidate uses a single fee input and zero prefunded token inputs.

The SDK preflights the entire signed candidate. A competing swap spends
the quoted destination before inclusion, so the SDK retains the command
and rebuilds against the confirmed successor. The case records the stale
submission and the reconstructed transaction separately. Each accepted
candidate is bounded by 14,000,000 cycles, 7,000 transaction bytes and
900 witness bytes.
[Exact two-pool transaction layout](../finance/README.md#migration-with-a-destination-pool-rebalance)

### Authorized pool policy migration

Run the finance node example with `--lane authorized-pool-migration`
and a fresh run directory. The SDK reserves an authority Cell out point,
freezes separate export and import entries, deploys them, and publishes
the exact authorization after both pools have been initialized. It
resolves the live policy and both predecessor states to build the signed
transaction.

The node observes an authorized swap and a complete source exit through
the explicit skip branch. The stale-state case requotes after a competing
destination swap and signs a new raw transaction with the original plan
and policy dependency. The negative cases exercise the immutable
authorization Lock, an absent dependency, an out-of-range selection, a
byte-identical authorization with a different Type ID, an ordinary old
pool lacking the migration entry, and an unapproved pool deployed under
the same valid import code.

Use the Developer default for source admission or run with
`--artifact-assurance independent` for Architect admission. The SDK
uses the same signing, CellDep resolution and node preflight in both
modes.
[Policy record and deployment order](../finance/README.md#authorized-migration-between-deployed-pool-policies)

### Inventory return-delta permissions

Run `--lane inventory-return-deltas` on the pinned node with Developer
defaults and with `--artifact-assurance independent`. Each run deploys
the direct, exact child and receipt Type routes and checks identical
signed ledger outcomes. Both routes with independent callbacks use the
same pool and vault policy as the direct baseline.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-inventory-assurance \
  target/inventory-returns-developer target/inventory-returns-architect \
  --cellc target/debug/cellc
```

The comparison reconstructs the discrete curve and per-asset postings
from signed predecessors and successors. It checks the authority and
wallet entry bindings, exact-result replay, and each rejection for an
ungranted phase. The live quote record binds both extension vaults and
the configured authority to the inputs of each signed swap. The fixture
also exercises SDK refusal of an ungranted before-swap or after-swap
adjustment on the check-only controller.
[Version 2 contract](../finance/inventory-settlement/README.md#version-2-returned-deltas)

### Shared inventory liquidity

Run `--lane inventory-shares` on the pinned node with Developer defaults
and again with `--artifact-assurance independent`. For each delivery path,
an independently funded provider joins an active pool, contributes stock
and both accrued LP fees, transfers part of the resulting position and
redeems the remaining shares. The lane records the signed mint, transfer,
redemption, capacity refund and verifier rejections. Its two swaps quote
from the live share configuration and enforce the same signed swap
limits as the return-delta controller.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-inventory-assurance \
  target/inventory-shares-developer target/inventory-shares-architect \
  --cellc target/debug/cellc
```

[Version 3 contract](../finance/inventory-settlement/README.md#version-3-shared-inventory-liquidity)

### Funded deferred inventory rebates

Run `--lane inventory-deferred-rebates` with Developer defaults and again
with `--artifact-assurance independent`. Both runs exercise the exact-child
and receipt Type deployments. Each checks two swaps against live inventory,
observes the exact funded rebate Cells, redeems the first and cancels the
second with both signatures. The paired checker decodes the signed orders,
reconstructs the curve and separate rebate, and follows the two issued
OutPoints into the terminal transactions.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-inventory-assurance \
  target/inventory-deferred-developer target/inventory-deferred-architect \
  --cellc target/debug/cellc
```

[Deferred rebate custody and witness contract](../finance/deferred-rebate/README.md)

### Governed inventory permissions

Run `--lane inventory-permission-updates` with Developer defaults and again
with `--artifact-assurance independent`. Both delivery paths revoke the
after-swap and post-add returns, observe the old quote's expiry and check
the denied rebate and charge against the live successor. A zero-return swap
and the granted post-remove result execute during the revocation. The
governor then restores the permissions and both previously denied results
execute against the current book.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-inventory-assurance \
  target/inventory-permission-developer target/inventory-permission-architect \
  --cellc target/debug/cellc
```

[Governed permission contract](../finance/inventory-settlement/README.md#governed-return-permissions)

### Check-only pool lifecycle hooks

Run `--lane hook-lifecycle-type` and `--lane hook-lifecycle-child` with the
pinned node. Each route commits the same initialization, add, remove,
donate and four swap operations. Use Developer defaults for one run and
`--artifact-assurance independent` for the paired Architect run. The
deployment builder writes the pinned callback identities and the complete
transaction still executes their required Script groups.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-hook-lifecycle \
  target/hook-type-developer target/hook-type-architect \
  target/hook-child-developer target/hook-child-architect \
  --cellc target/debug/cellc
```

The comparison decodes the signed pool and Hook predecessors, verifies the
ordered phase commitments and reconciles wallet and reserve balances.
It replays Developer admissions from frozen sources and independently
verifies the deployed Architect ELFs.

### One manager across two pools

Use the [pinned-node prerequisites](#disposable-financial-node-example) and
run each lane with a fresh directory for each assurance mode.

```bash
for delivery in child receipt; do
  for assurance in compiled independent; do
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /absolute/path/to/pinned-ckb-source \
      --ckb-bin /absolute/path/to/pinned-ckb \
      --cellc /absolute/path/to/cellc \
      --lane "route-hook-${delivery}" --artifact-assurance "${assurance}" \
      --run-dir "target/route-hook-${delivery}-${assurance}"
  done
done

cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-route-hook \
  target/route-hook-child-compiled target/route-hook-child-independent \
  target/route-hook-receipt-compiled target/route-hook-receipt-independent \
  --cellc target/debug/cellc
```

The comparison reconstructs the ordered approval, reserve lineage, fee
rounding and asset movements from the signed transactions. It compares both
reserve legs under the same caps and checks that the original trader
recovers the funded X after a rejected route. It also replays frozen Developer
bundles and verifies Architect artifacts through the standalone checker.

[Hook contract and transaction roles](../finance/route-hook/README.md)

### Replay financial solvency across a signed history

`check-finance-solvency` consumes a Developer run and its paired Architect
run from the [pinned-node fixture](#disposable-financial-node-example). Pass
the compiler snapshot from that pair. The command writes a versioned JSON
report with the signed transaction identities, committed balance sheets,
deployment OutPoints and rejected candidates.

```bash
lane=concentrated-mixed-extension-child
for assurance in compiled independent; do
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /absolute/path/to/pinned-ckb-source \
    --ckb-bin /absolute/path/to/pinned-ckb \
    --cellc /absolute/path/to/cellc \
    --lane "$lane" --artifact-assurance "$assurance" \
    --run-dir "target/$lane-$assurance"
done
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-solvency "target/$lane-compiled" "target/$lane-independent" \
  --cellc "target/$lane-compiled/toolchain/cellc" --output "target/$lane-solvency.json"
```

Use `concentrated-mixed-extension-type` for Type delivery, then run
`compare-finance-concentrated-extension` on the two pairs to compare the
verified settlement economics. The solvency command also accepts
`concentrated-multi-position-batch` and
`concentrated-multi-position-batch-replay`, which have their own
`compare-finance-ordered-batch-architectures` command. Select `native-pool`
for the ordinary wallet and LP transitions or `backed-claims` for the
standalone vault and ticket lifecycle.

Each checkpoint replays the exact signed transaction and derives the live
Cell set from prior outputs. The accounting model independently checks
asset issuance and conservation, backing by individual vault, reserve
allocation, and capacity including occupied storage and transaction fees.
The report leaves cycle measurements empty when the node did not return a
cost for a rejected candidate.

[Financial model and evidence scope](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#stateful-differential-solvency)

### Replay a generated native Claim campaign

Run the same seed in both assurance modes against the pinned disposable
node. Use a fresh run directory for each invocation.

```bash
seed=8231
run_root="target/finance-node/native-claim-campaign-$seed"
for assurance in compiled independent; do
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --ckb-repo /absolute/path/to/pinned-ckb-source \
    --ckb-bin /absolute/path/to/pinned-ckb \
    --cellc /absolute/path/to/cellc \
    --lane native-claim-campaign --native-campaign-seed "$seed" \
    --artifact-assurance "$assurance" --run-dir "$run_root/$assurance"
done
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  check-finance-solvency "$run_root/compiled" "$run_root/independent" \
  --cellc "$run_root/compiled/toolchain/cellc" --output "$run_root/solvency.json"
```

Use seed `4410178` for the second archived plan. The node and CKB-VM tests
use the same generator and BigInt model. Each node report records the
generated plan and the amounts observed after every signed transaction.
The solvency replay checks the live pool principal, LP supply and both
holders' tracked wallets and Claims against those postings. Native wallet
deltas use each fixture's opening balance as their baseline.

[Campaign results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#generated-native-claim-campaign)

### Replay a generated concentrated range campaign

The split and unified lanes take the same seed as the signed CKB-VM test.
Each node run opens four ranges, executes the generated operations, and
reconstructs the tick index from committed blocks. Use fresh run directories.

```bash
seed=8231
run_root="target/finance-node/range-campaign-$seed"
for design in split unified; do
  for assurance in compiled independent; do
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /absolute/path/to/pinned-ckb-source \
      --ckb-bin /absolute/path/to/pinned-ckb \
      --cellc /absolute/path/to/cellc \
      --lane "range-campaign-$design" --range-campaign-seed "$seed" \
      --artifact-assurance "$assurance" --run-dir "$run_root/$design-$assurance"
  done
  cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
    check-finance-solvency "$run_root/$design-compiled" "$run_root/$design-independent" \
    --cellc "$run_root/$design-compiled/toolchain/cellc" --output "$run_root/$design-solvency.json"
done
cargo test --locked -p cellscript --test finance_concentrated_pool \
  generated_mixed_range_campaign_agrees_under_split_and_unified_receipts
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-range-campaign "$run_root/split-solvency.json" "$run_root/unified-solvency.json" \
  target/finance-concentrated-campaign/0000000000002027/split/campaign.json \
  --output "$run_root/comparison.json"
```

For the second plan, use seed `4410178` and the VM archive directory
`0000000000434b42`. The solvency checker binds the generated observations
to the signed Cells and proof tapes. The comparison matches every
economic posting against the VM history under the same resource ceilings.

[Campaign results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#pinned-node-concentrated-liquidity-replay)

### Replay a generated mixed extension campaign

Run both extension deliveries with the same seed under both assurance
modes. The plan uses Node.js for the independent BigInt ledger. Each run
opens two Positions and two Claim vaults, crosses a shared boundary with
both legs of every mixed pair, updates the signed fee policy twice, and
settles the remaining extension, treasury and Claim liabilities. Use fresh
run directories.

```bash
seed=8231
run_root="target/finance-node/extension-campaign-$seed"
for design in child type; do
  for assurance in compiled independent; do
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /absolute/path/to/pinned-ckb-source \
      --ckb-bin /absolute/path/to/pinned-ckb \
      --cellc /absolute/path/to/cellc \
      --lane "extension-campaign-$design" --extension-campaign-seed "$seed" \
      --artifact-assurance "$assurance" --run-dir "$run_root/$design-$assurance"
  done
  cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
    check-finance-solvency "$run_root/$design-compiled" "$run_root/$design-independent" \
    --cellc "$run_root/$design-compiled/toolchain/cellc" --output "$run_root/$design-solvency.json"
done
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-extension-campaign "$run_root/child-solvency.json" "$run_root/type-solvency.json" \
  --output "$run_root/comparison.json"
```

Use seed `4410178` for the second plan. The solvency reports record signed
order terms, Claim and wallet debits, vault balances after the first leg,
tick crossings and the replayed closing balance sheet. The comparison
binds both reports by digest and measures the eight pair transactions
under shared resource ceilings.

[Campaign results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#generated-mixed-extension-campaign)

### Replay a generated two-hop route campaign

Two wallet holders trade over four authenticated pools. Each settlement
splits the trade across two pool-disjoint constant-product and concentrated
paths. The model checks every feasible partition, each signed leg and the
three-asset balance sheet after every commitment. One holder's route is
rebuilt from confirmed successors after the other holder commits first.

```bash
seed=8231
run_root="target/finance-node/route-campaign-$seed"
for design in split unified; do
  for assurance in compiled independent; do
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /absolute/path/to/pinned-ckb-source \
      --ckb-bin /absolute/path/to/pinned-ckb \
      --cellc /absolute/path/to/cellc \
      --lane "route-campaign-$design" --route-campaign-seed "$seed" \
      --artifact-assurance "$assurance" --run-dir "$run_root/$design-$assurance"
  done
  cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
    check-finance-solvency "$run_root/$design-compiled" "$run_root/$design-independent" \
    --cellc "$run_root/$design-compiled/toolchain/cellc" --output "$run_root/$design-solvency.json"
done
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-route-campaign "$run_root/split-solvency.json" "$run_root/unified-solvency.json" \
  --output "$run_root/comparison.json"
```

Use fresh run directories and Node.js for the independent BigInt model.
Use seed `4410178` for the second generated plan. The comparison matches
pool trajectories up to one consistent relabeling of the two
constant-product pools and the two concentrated pools.

[Campaign results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#generated-two-hop-route-campaign)

### Replay a generated Position migration campaign

The owner migrates shares through three partial withdrawals and a full
exit with the existing immutable permit. A separate trader submits two
ordered same-pool pairs on the destination. The first pair makes the
owner's unsigned migration stale. The owner rebuilds with the original
command and later collects the whole-unit fees from both Positions. Use
Node.js for the independent ledger and a fresh directory for each run.
Reuse one compiler snapshot across the matrix so a Cargo rebuild cannot
change the compiler between the node runs.

```bash
seed=8231
run_root="target/finance-node/migration-campaign-$seed"
mkdir -p "$run_root/toolchain"
cp /absolute/path/to/cellc "$run_root/toolchain/cellc"
for design in split unified; do
  for assurance in compiled independent; do
    cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
      --ckb-repo /absolute/path/to/pinned-ckb-source \
      --ckb-bin /absolute/path/to/pinned-ckb \
      --cellc "$run_root/toolchain/cellc" \
      --lane "migration-campaign-$design" --migration-campaign-seed "$seed" \
      --artifact-assurance "$assurance" --run-dir "$run_root/$design-$assurance"
  done
  cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
    check-finance-solvency "$run_root/$design-compiled" "$run_root/$design-independent" \
    --cellc "$run_root/$design-compiled/toolchain/cellc" --output "$run_root/$design-solvency.json"
done
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-migration-campaign "$run_root/split-solvency.json" "$run_root/unified-solvency.json" \
  --output "$run_root/comparison.json"
```

Use seed `4410178` for the second plan. The comparison checks the complete
signed histories and reports all four migration measurements under the
same limits.

The same lanes accept `--migration-position-dispatch tagged`. Use separate
run directories and repeat both assurance modes for each receipt design.
The replay checks the two selected Type records against the same signed
command, permit, fees, and balance transitions. To compare dispatch, keep the
receipt design and seed fixed and pass the single-entry replay first.

```bash
cargo run --locked -p cellscript-tools --bin cellscript-tools -- \
  compare-finance-migration-campaign single-solvency.json tagged-solvency.json \
  --axis dispatch --output dispatch-comparison.json
```

[Campaign results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#generated-position-migration-campaign)

### Measure archived Script rejection costs

After both pinned-node runs exit, export each run's canonical blocks with
the pinned CKB executable. Keep the export alongside the original
`finance-node-report.json` and chain specification.

```bash
/absolute/path/to/pinned-ckb -C target/route-hook-child-compiled/ckb-node \
  export --target - > target/route-hook-child-compiled/chain-export.jsonl
/absolute/path/to/pinned-ckb -C target/route-hook-child-independent/ckb-node \
  export --target - > target/route-hook-child-independent/chain-export.jsonl
```

Save a replay request with one or more pairs. Paths resolve from the
repository root.

```json
{
  "pairs": [
    {
      "developer": "target/route-hook-child-compiled",
      "architect": "target/route-hook-child-independent"
    }
  ],
  "output": "target/finance-node-script-costs.json"
}
```

```bash
CELLSCRIPT_FINANCE_NODE_COST_RUNS=target/finance-node-script-cost-request.json \
  cargo test --locked -p cellscript --test finance_node_costs -- --ignored
```

The [frozen case inventory](../../tests/fixtures/finance_node_script_limits.json)
covers the Claim route, the four-owner ordered batch, both two-pool
hook lanes, both concentrated mixed-extension lanes and both multi-pool
Position batch lanes. The report includes signed
transaction sizes, replay intervals, the first rejecting Script group and
its cost including child execution.

[Rejection measurement and architecture results](../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#script-costs-through-first-rejection)

### Atomic concentrated Position migration

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane concentrated-position-migration \
  --run-dir target/finance-node/concentrated-position-migration-developer
```

The command uses Developer source admission by default. For the paired
Architect run, use a fresh `--run-dir` and add
`--artifact-assurance independent`. Keep the same CKB, SDK and compiler
versions.

The fixture deploys distinct pool and Position Types and publishes their
exact authorization under a native Type ID. It reconstructs both live tick
trees from confirmed blocks, signs a migration with the original holder,
and submits it with the standard SDK. It checks that a competing
destination update makes the original signed transaction stale, then
rebuilds and signs with the same serialized command. Both settlements
reuse the withdrawal proceeds, refund the remainder to the holder, and
keep the source fees and fractional carry after a full liquidity exit.
The command shown runs the explicit skip option. Select
`concentrated-position-migration-split` for a destination swap with
separate swap and funding receipt Types or
`concentrated-position-migration-unified` for the same operation with one
receipt Type. Each architecture supports the Developer default and the
Architect's explicit independent assurance setting.

After running a Developer and Architect pair, check both run directories
with the same `cellc` used for those runs.

```bash
cargo run --locked -p cellscript-tools -- check-finance-migration-assurance \
  target/finance-node/concentrated-position-migration-developer \
  target/finance-node/concentrated-position-migration-architect \
  --cellc target/debug/cellc
```

Use this command separately for the split and unified receipt lanes. It
compares the ELFs and signed node cases, checks the evidence for every
authored group in the captured bundles, replays both Developer migration
settlements from their frozen sources, and runs standalone production
verification on the Architect ELFs against their frozen sources.
The checker also resolves the Recipe for each settlement and derives
the withdrawn principal, destination funding, wallet refunds and
source fee carry from the signed Cells and receipt tape.

[Exact transaction layout](../finance/concentrated-position-migration/README.md#atomic-withdrawal-and-redeposit)

### CKB temporal admission

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane temporal \
  --run-dir target/finance-node/temporal
```

Use a fresh run directory. The fixture funds standard wallet Cells on the
pinned private node. It rejects a signed candidate with a reserved
`since` flag. It then submits six separate signed payments, covering both
modes for each of block number, epoch fraction and timestamp. Each payment
is first rejected as immature. The test records the adjacent node tips
where preflight last rejected and first accepted the original signed
bytes, submits at first acceptance, and checks the lower bound against the
actual inclusion block. Timestamp checks use the inclusion parent's median
time and observe the node's RFC 0028 activation for relative timestamps.

The fixture also preflights one self-payment with a known historical
HeaderDep, observes its wallet timer expire, and preflights and includes
the same signed bytes. The report retains both timestamps and the exact
historical header hash. See [CKB RFC 0017](https://github.com/nervosnetwork/rfcs/blob/master/rfcs/0017-tx-valid-since/0017-tx-valid-since.md)
and the [pinned verifier](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/verification/src/transaction_verifier.rs).

### LP ownership and portfolio observations

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /path/to/pinned/ckb --ckb-bin /path/to/pinned/ckb-binary \
  --cellc target/debug/cellc --lane lp-portfolio \
  --run-dir target/finance-node/lp-portfolio
```

Use a fresh run directory. The fixture creates a constant-product pool,
transfers part of its LP supply to a second wallet, and exercises a private
chain rollback before reincluding the identical signed transfer. It uses
the existing LP Type and standard Lock signatures. The receiver increases
liquidity, merges the received and minted LP Cells, then redeems part and
finally all of its shares. The original holder retains its remaining
shares. The report binds each observation to the selected block and exact
holding OutPoints. The final observed portfolios match a clean node replay.
Each lifecycle transaction is capped at 6,000,000 cycles, 6,144 serialized
bytes and 768 witness bytes.

The fixture covers observable constant-product LP ownership. Concentrated
position management, native range-fee collection, delegation and mandatory
on-chain notifications remain separate. The observation API holds no
signing material or mutation capability.

The [whole-operation freeze history](resource-limits-history/whole-operation-decision-v1.json)
retains pilot identities, the earlier shared scope-label defect and the exact
identity-only correction. All case metrics, availability bindings and numeric
ceilings survived that correction unchanged. A successful business run and a
successful budget validation remain separate outcomes.

### Signed swap intents

The `signed-intent` lane uses the same pool, live nonce, final transaction
and SDK-signed delegate Lock for registered authorization and a detached
BIP340 signature. It submits both variants to the node's dry run and
transaction-pool checks before consuming their shared predecessors.
The separate lifecycle runs commit both modes, replace a quoted pool
predecessor, revoke an outstanding owner signature and close the mandate
with an owner refund. Genesis is the first HeaderDep for registration and
execution.

Build the pinned NovaSeal BIP340 verifier using the reproduction instructions in
the [signed-intent package](../finance/signed-intent/README.md). Pass that ELF
to the node example together with the existing pinned node and compiler.

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /absolute/path/to/pinned-ckb-source \
  --ckb-bin /absolute/path/to/pinned-ckb \
  --cellc /absolute/path/to/cellc \
  --bip340-elf /absolute/path/to/novaseal_btc_verifier_riscv \
  --lane signed-intent \
  --run-dir target/finance-node/signed-intent
```

The run report includes matching raw transaction hashes, separate
witness-inclusive transaction hashes, measured cycles and byte sizes,
and the actual BIP340 CellDep. It also records the executing Lock and exit code
when a transaction omits the genesis dependency or selects another canonical
header from the same private chain. The nonce cases preflight competing
transactions against one live mandate. The fixture commits the selected
winner and sends each original losing transaction to the node after the
mandate Cell is consumed.

Run the lane with Developer defaults and with `--artifact-assurance
independent`, then qualify the pair with
`cellscript-tools check-finance-delegated-settlement-assurance` using the
same compiler snapshot. The checker traces the signed nonce predecessor,
funding and owner refund and replays the losing candidates' original
frozen-source admissions.

### Two-mandate swap batches

Use the [signed swap command](#signed-swap-intents) with
`--lane signed-batch-intent` and a fresh `--run-dir`. The fixture opens two
pools for two owners using the same asset pair. One native delegate signs the
atomic transaction. The node compares two registered permits, two detached
permits and a mixed pair against identical raw bytes. A competing swap moves
one pool, and a subsequent revocation moves one mandate. The fixture checks
the rebuilt, replayed, revoked and recovered transactions and records the
canonical owner messages and nonce lineage.
[Batch transaction layout](../finance/signed-intent/README.md#two-mandate-batch)

### Delegated typed-asset claim redemption

The `signed-claim-intent` lane compares registered and detached authorization
against the same live mandate, vault, reserve, Claim Cell and final SDK-signed
transaction. It spends the original vault in a separate holder redemption,
then rebuilds the delegated redemption with the same owner signature. The
fixture also confirms nonce use, owner revocation, full claim redemption and
owner recovery of the original Claim Cell capacity.

```bash
cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
  --ckb-repo /absolute/path/to/pinned-ckb-source \
  --ckb-bin /absolute/path/to/pinned-ckb \
  --cellc /absolute/path/to/cellc \
  --bip340-elf /absolute/path/to/novaseal_btc_verifier_riscv \
  --lane signed-claim-intent \
  --run-dir target/finance-node/signed-claim-intent
```

Use the [delegated Claim package](../finance/signed-claim-intent/README.md)
for the witness layout and verifier build. Inspect `finance-node-report.json`
for the paired transaction hashes, exact cycle counts and final live reserve.
Run the lane with Developer defaults and with `--artifact-assurance independent`.
Pass those run directories to `cellscript-tools check-finance-delegated-settlement-assurance`
with the same `--cellc` binary to reconcile the signed payouts, Claim backing
and nonce successors and replay each committed Recipe settlement.

### Delegated native CKB claim redemption

Run the same command with `--lane signed-native-claim-intent` and a fresh
`--run-dir`. This selects `verify_native` and the native digest domain.
The fixture signs identical raw transactions with the two mandate witnesses.
It confirms that the native payment deducts exactly the approved amount from
the vault, the delegate covers the recipient Cell's occupied capacity, and
the owner recovers the original custody Cell capacity after the full burn.
The report records both admission results and the final zero-backed vault.

### Delegated concentrated Position fees

Run the same command with `--lane signed-position-intent` and a fresh
`--run-dir`. The lane issues both assets, opens and funds a range, and
transfers one Position into a scoped mandate. It compares registered and
detached authorization with identical raw transaction bytes and confirms
collection after an independent donation moves the pool. Both forms use
the same authenticated live Position fee quote as the direct owner builder.
A new quote selects the confirmed successor before the delegate rebuilds
and signs. It also exercises
a one-sided fee collection, exact release to the beneficiary, nonce reuse,
revocation, and owner recovery of the Position and mandate capacity.
[Position mandate layout](../finance/signed-position-intent/README.md)

Run the two-mandate, native Claim and Position fee lanes in both
assurance modes. The same `check-finance-delegated-settlement-assurance`
command accepts each matching pair. It replays the committed Recipe
bundles and reconciles swap reserves and refunds, native payment
capacity, and Position accrual and release.
