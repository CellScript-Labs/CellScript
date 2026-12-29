# DeFi Roadmap I on the 0.40 branch

## Candidate and scope

The first-party run uses [revision `a98cbce7`](https://github.com/CellScript-Labs/CellScript/commit/a98cbce7132fff2ea9a385cfb372a2e4c765961a)
on the 0.40 branch, with workspace version `0.40.0-alpha.1` and source
contract v17. Start from that revision when reproducing the measurements.
The [programme](https://github.com/CellScript-Labs/CellScript/issues/43)
accepts first-party executable evidence under its 14 December decision.
The evidence covers the finite application profiles below. Beta 1, Finance II,
an external audit, a public network deployment and release approval are out of scope.

The [capability inventory](https://github.com/CellScript-Labs/CellScript/blob/a98cbce7132fff2ea9a385cfb372a2e4c765961a/tests/fixtures/finance_m0_evidence_inventory.json)
links FIN-01 through FIN-29 to an owner, a hashed model or checker, a domain
boundary, an accepted and a rejected VM case and an integrated node run.
It replaces the missing inventory for this candidate. The objects
`628addedd8e8dec1c821a3de5f83152111fc85c5` and
`3187c02f13ab3b6ae7da95f8e8b5abaeadea156e` cited by
[#60](https://github.com/CellScript-Labs/CellScript/issues/60) were
unavailable during the baseline investigation. This run gives no new
attestation for either historical object.

The [machine-readable results](DEFI_ROADMAP_EVIDENCE.json) include the
model inventory digest, candidate hashes, per-mode node report digests, VM
archives, measured ceilings, prior attempts and gate log digests.

The [binder](https://github.com/CellScript-Labs/CellScript/blob/a98cbce7132fff2ea9a385cfb372a2e4c765961a/tests/finance_roadmap.rs) checks the VM cases against
their original archives, pins the node and SDK revisions, requires a clean
candidate and a shared deployment in each pair, then produces
`receipts.json`. A node anchor demonstrates an integration for the row.
Its companion VM negatives and off-chain boundaries retain their own evidence
levels. The dedicated economic checkers below adjudicate the transactions.

## Command acceptance for FIN-25

[The four criteria](https://github.com/CellScript-Labs/CellScript/issues/75)
apply to named application transactions. Each protocol selects its own
command vocabulary, authorization, deployment and limit checks. Users cannot
concatenate arbitrary commands into an executable script.

| Criterion | Evidence and boundary |
| --- | --- |
| Initialise, provide, withdraw, swap, reopen and refund | The funded genesis and pool runs check real initial deposits. The [migration campaign](../../../crates/cellscript-tools/src/finance_assurance/solvency/migration_campaign.rs) consumes live predecessors, partitions principal and fees and checks the new Position after settlement. The two receipt designs, pure and split routes, funded Claims and native sweeps retain their own input caps, output floors and refund owners. A policy with no authorized spend path cannot migrate. |
| Repetition, optional paths and settlement | The swap or skip choice binds a complete alternative. A failing selected action rejects its transaction. The [ordered batch](../../../examples/ckb-sdk-builder/examples/finance_node/concentrated_ordered_batch.rs) admits signed one- and two-command preflights. Only the eight-command four-owner settlement is committed. Replay applies postings in order. Temporary proceeds are unavailable before the step that earns them. |
| Rejection and rebuild | The [independent decoder](../../../crates/cellscript-tools/src/finance_assurance/ordered_settlement.rs) checks the count and tape changes. Zero, nine, unknown tag 4, future credit, a diverted payment, invented opening and excess forfeiture all reject. The signed intent, custody, scoped fee, hook and migration fixtures also cover stale predecessors, changed authority, exhausted nonce, missing authorization, changed fees and failed selected execution. A rebuild obtains current Cells and signs a new transaction under the original limits. |
| SDK, model, VM and cost | The checks compare signed transactions, owner and pool deltas and the final live Cells. The [Script budgets](../../../tests/fixtures/finance_node_script_limits.json) cap the ordered batch at 16M cycles, 14,336 signed bytes and 10,240 witness bytes, and the Claim route at 7M, 8,192 and 1,024. The [chain replay](../../../tests/finance_node_costs.rs) uses canonical exports and records first rejection separately from successful execution. |

## Differential acceptance for FIN-29

[FIN-29](https://github.com/CellScript-Labs/CellScript/issues/79) combines
the inventory with stateful checks at these boundaries.

- **Ranges and repeated operations.** The generated range cases use seeds
  8231 and 4410178. They check active and inactive positions, overlapping
  fee accrual, tick crossings, withdrawals, donations and settlement through
  the split and unified receipts. The route, migration and extension
  comparisons retain the same seeds. The ordered batch checks a shared
  pool and separately funded wallets.
- **Exact output with a native bridge.** The
  [SDK](../../../examples/finance_client/claim_swap_plan.rs) reverse-quotes
  two distinct token Types and pools. The holder prefunds the native leg.
  [Independent replay](../../../crates/cellscript-tools/src/finance_assurance/solvency/native_mixed.rs)
  checks the sequential transactions and their atomic equivalent. The
  first leg spends 5,133 units from a Claim of 15,000 and leaves 9,867
  backed units. The second spends 506,570,216 shannons for 5,000 destination
  units. The holder recovers exactly that native principal in the first leg.
  Storage, change, token balances and the sponsor fee stay separate.
  An insufficient cap and a diverted refund reject. No output of the
  transaction serves as its own input.
- **Redirected concentrated payout.** The first additional run at
  `c53e6b78` failed because the fixture expected the second Claim group
  to reject first. The deployed swap receipt reported exit 47 at
  `Outputs[15].Type`. The [paired checker](../../../crates/cellscript-tools/src/finance_assurance/range_claim_batch.rs)
  requires the matching deployment and source for that receipt or for the
  second Claim at `Inputs[6].Type`. It compares every resolved input, the
  raw transaction with just the second payout Lock replaced and the
  witness fields outside the signing Locks. An earlier group, a mismatched
  code hash or a different exit fails the check. The corrected pair passed
  with the receipt reporting the rejection.
- **Deltas and solvency.** The
  [independent ledger](../../../crates/cellscript-tools/src/finance_assurance/solvency.rs)
  replays committed histories and distinguishes pool principal, LP rights,
  Claim backing, owner balances, fees, native capacity and refunds.
  Hook and receipt checks bind the selected deployment and permission to
  its settlement. Inventory changes require funded deltas. The comparisons
  test the listed states and input domains. They give no universal solvency
  guarantee.
- **Time and observers.** Wallet refusal at the signing or submission
  deadline does not expire a previously signed transaction at consensus.
  [Subscriber tests](../../../tests/support/finance_concentrated_transfer_close.rs)
  exercise a full 64-subscriber set and a consumer that mutates a detached
  notification. Later readers and replay retain the original Position.
  Observation history and rollback are checked against the selected branch.

## Recovery and operation budgets

The [earlier failure](../../CELLSCRIPT_FINANCE_RESOURCES.md#authoring-v17-replay)
remains part of the record. On `cdf0d830`, the reference builder and the
Recipe each materialized the same resolved transaction. The
[packing change](../../../examples/ckb-sdk-builder/examples/finance_node/packing.rs)
shares a successful SDK serialization only within the current sample and
the two most recent requests. It checks all resolved fields, including the
witnesses. Lineage-bearing requests bypass reuse. Each path still resolves
and balances its own request. Lookup and repeated preparation time count
toward the original event. Signing, verification, live state, submission
and failures are never reused.

| Recovery operation | Baseline calls | Candidate calls | Existing ceiling |
| --- | ---: | ---: | ---: |
| Three pool conflicts, each | 4 | 2 | 3 |
| Disjoint control | 4 | 2 | 3 |
| Requote and rebuild | 6 | 3 | 4 |
| Fill against cancellation | 9 | 5 | 7 |

Three fresh pilots supplied only executable, source and deployment identities
for separate candidate files. The historical files stay unchanged. The binder
reconstructs the expected file from the original limits and compares both the
entire JSON value and the measured file digest. A different numeric limit,
case order or profile fails this check.

| Final candidate | Checked per mode | Compiled ms | Independent ms |
| --- | ---: | ---: | ---: |
| Recovery | 10 | 19,709 | 26,651 |
| Whole operation C4 | 26 | 27,945 | 36,664 |
| Reference | 68 | 25,822 | 31,048 |
| Second | 68 | 26,476 | 34,745 |

The table reports elapsed wall time for the complete runs that passed.
The first independent reference run exceeded two commit observation limits. The
second allocation funding observation took 556.66 ms against 550 ms and
the second aggregate maker payment took 612.42 ms against 555 ms.
Both modes were repeated together using the frozen inputs. The other
three pairs passed on their first attempt on this revision. Both full
profiles made 60 SDK packing calls with 37 reuses per run. The
candidate's earlier attempts are included under `prior_attempts`.

The earlier `38209dd1` and `c53e6b78` runs also encountered intermittent
RPC, journal and observation overruns, including a 17-second journal
measurement under concurrent host load. They are kept separately. The
measured successes establish feasibility within the original limits on
this host. They do not establish repeatable latency, a percentile or
network throughput.

## Acceptance totals

| Evidence | Result |
| --- | --- |
| Financial tests | 178 regular tests across 30 targets, 8 assurance tool tests and 11 tests with explicit prerequisites passed. The node example separately passed 29 tests. |
| Fresh CKB-VM replay | 46 archives and 926 cases. The VM accepted 513 and rejected 413 as expected. |
| Frozen VM costs | All 164 cases in 11 namespaces passed, including 57 valid and 107 rejected transactions. |
| Paired private nodes | 89 financial pairs with 2,159 commitments per mode, plus one Work Order control with three commitments per mode. All 180 reports identify the same candidate. |
| Independent accounting | 41 paired solvency reports, plus specialized settlement, time, inventory, fee, retirement and migration checks. The two seeds passed each of the range, route, extension and migration comparisons. |
| Canonical chain costs | Eight paired lanes with identical signed bytes and execution costs in both modes. All 16 accepted and 43 rejected cases met their ceilings. |

These counts describe different levels of the same fixtures. Do not sum
test, transaction, replay and cost counts. The two assurance modes are
**Developer** (`compiled`, frozen source replay) and **Architect**
(`independent`, standalone artifact checks). Both are first-party runs.
The Work Order provides a non-financial control for the shared Recipe
path. Temporal, native settlement and inventory liquidity use direct
signed node assertions and paired report checks.

| Signed operation | Cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| First leg of the sequential Claim route | 4,910,270 | 3,562 | 486 |
| Second leg of the sequential Claim route | 4,610,822 | 2,758 | 398 |
| Atomic Claim route | 6,427,396 | 5,567 | 730 |
| Ordered eight-command settlement | 8,920,076 | 8,971 | 4,662 |

These are successful full transactions. A rejected case records the
ordered replay cost through the first failing group. Separately replayed
groups are never added to a successful or rejecting transaction total.

The local `acceptance.tar.zst` archive has SHA-256
`24e2771dd080689da905b232d58296ea11fa859e84cc0489a028be3b3ecaddcf`.
It contains the financial test archives, candidate executables, the original
timing attempt, paired receipts, canonical exports for Script cost replay
and comparison results. The archive omits disposable peer identities, node
database files and redundant compiler copies. The repository tracks the
compact index and reproduction procedure.

The gate rechecks also exposed stale non-financial evidence on the Alpha 1
branch. The two independent builds agreed on the anchor artifacts. Only
lowering, source map, bundle and inventory identities were refreshed.
The signed fixture transactions, ELF hashes and measured budget fields
matched before the update. The NovaSeal unit fixture now matches the
pinned manifest byte for byte. The external source pin is unchanged.

### Repository gates

The `commit`, `dev`, `backend` and `ci` gates passed. The latter three
each used a separate clean checkout of `a98cbce7`. Backend included the
pinned CKB stateful scenarios and `counter_node_acceptance`.

In the first CI run the Registry PostgreSQL contract observed one audit
event where it expected two. With a fresh local PostgreSQL cluster and
`VITEST_MAX_WORKERS=1`, the Registry suite passed. A complete run of
`VITEST_MAX_WORKERS=1 ./scripts/cellscript_gate.sh ci` then exited zero,
including 215 Registry tests passed, eight skipped and the website build.
The worker setting applies to the test runner. No Registry assertion,
fixture or implementation changed. The original parallel failure remains
unexplained. The gate digests in the index distinguish the two runs.

The later documentation commit adds this report, the index and links.
No release gate or external deployment was requested.

## Reproduction

Use a clean checkout with the pinned submodules and the website's locked
TypeScript dependency. The sibling CKB source is
`f7fa4436737756f97a24e254f22c13a36316ecea` (0.207.0), the sibling Rust SDK
is `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce` (v5.1.0), and the
[NovaSeal verifier](../../../examples/finance/signed-intent/README.md#executable-evidence)
uses `acbc79ab767f62ce238b90d03425d1bc2438d48b` with CKB data hash
`988bab12eab02ebfccc2d2a84da46f4119c5343797ada24104683e61cd07d26e`.
Use Rust 1.97.1 and Node 22. Set `CKB_BIN` and `CELLSCRIPT_FINANCE_BIP340_ELF` to the
absolute paths of those executables. Use a fresh output directory. Keep
the pilot, failed samples, original logs, signed transactions, chain
exports, compiler snapshot and all comparison results with the receipts.

```bash
set -euo pipefail
export CELLSCRIPT_CKB_REPO="$(realpath ../ckb)"
export CELLSCRIPT_NOVASEAL_ROOT="$(realpath ../NovaSeal)"
export CELLSCRIPT_FINANCE_ROADMAP="$PWD/target/roadmap/runs/accept"
export FINANCE_BIN_DIR="$PWD/target/roadmap/build/debug"
export RUST_MIN_STACK=33554432 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_TEST_OPT_LEVEL=1
CARGO_PROFILE_DEV_OPT_LEVEL=2 CARGO_TARGET_DIR="$PWD/target/roadmap/build" \
  cargo build --locked -p cellscript --bin cellc -p cellscript-tools --bin cellscript-tools \
  -p cellscript-ckb-sdk-builder-example --example finance_node
cargo test --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- --test-threads=1
args=()
for f in tests/finance_*.rs; do
  t=${f##*/}
  args+=(--test "${t%.rs}")
done
cargo test --locked -p cellscript --no-fail-fast "${args[@]}" -- --test-threads=7
cargo test --locked -p cellscript-tools --bin cellscript-tools finance_assurance:: -- --test-threads=1
cargo test --locked -p cellscript --no-fail-fast --test finance_allocation_model --test finance_protocol --test finance_concentrated_pool -- --ignored --test-threads=1
cargo test --locked -p cellscript --no-fail-fast --test finance_settlement_model --test finance_archive_replay -- --ignored --test-threads=1 --nocapture
CELLSCRIPT_FINANCE_COST_SCOPE=pool,orders,c1,c2,c3,pool-boundaries,c1-layout,pool-admission,pool-math-direct,pool-math-relation,c3-mode-boundaries cargo test --locked -p cellscript --test finance_costs full_financial_operation_vm_resource_acceptance -- --ignored --nocapture
runner=./scripts/cellscript_finance_roadmap.sh
"$runner" pilot
while read -r lane; do
  "$runner" pair "$lane"
done < <("$runner" lanes)
"$runner" validate
```

The [runner](../../../scripts/cellscript_finance_roadmap.sh) requires
a clean candidate throughout. Run measured lanes without concurrent
builds when investigating host timing. A failed run keeps its directory.
Archive that pair separately before repeating both modes. Keep each
attempt's outcome. Use a fresh checkout per repository gate to avoid
sharing mutable test outputs.
