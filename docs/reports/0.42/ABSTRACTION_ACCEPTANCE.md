# Acceptance of the abstraction strategy on 0.42

[Policy issue 192](https://github.com/CellScript-Labs/CellScript/issues/192) · [Implementation issue 195](https://github.com/CellScript-Labs/CellScript/issues/195) · [Strategy RFC](../../CELLSCRIPT_ABSTRACTION_STRATEGY_RFC.md) · [Review guide](../../CELLSCRIPT_ABSTRACTION_REVIEW.md) · [Measurements](ABSTRACTION_MEASUREMENTS.md)

**Decision.** Retain `cellscript-unified-v1` and the current ABI. Ship the
opt-in native explanation and the regression checks on the development
branch. Keep the existing application definitions. No public policy
switch, new language syntax, default pass change, production deployment
or release is authorized by these results.

**Why.** A successor relation removes repeated author decisions and
preserves the measured obligations. The rollover erases exactly. A direct
17 B enum saves 668 cycles for one populated result while adding 96 B
of ELF and 16 B of peak stack. A real quote saves cycles on all five
successes and costs more on two failures. A wrapped result costs more on
every tested path. Changing the inlining budget did not remove its
transfers. These results support explaining the cost and retaining the
author's type.

## Decision procedure

1. State the author's rule and the explicit control. Identify the role,
   coordinate, path, first failure, effects and authority of each obligation.
   Keep source checks, runtime checks and external assumptions distinct.
   Reject weaker checks or changed behavior before comparing resources.
2. For each metric and path take abstract minus explicit on one revision.
   To price a compiler change, also subtract the earlier explicit result
   from the new explicit result, and do the same for the abstract form.
   Keep signed bytes fixed when possible. Otherwise document every
   normalized field. Reject a changed subject or budget.
3. Compare only the required evidence kind. A measured maximum cannot
   prove an upper bound. An estimate cannot meet a measured limit.
   Refer to one observation once, even when several checks share it.
   A missing required observation leaves the decision incomplete.
4. Apply every ceiling separately. Accept automatic replacement only for
   an admitted change that improves at least one required coordinate and
   worsens none on any required path. Retain ties. Reject a dominated
   change. A mixed result requires an explicit decision, named benefit,
   owner and limits. A different public type needs its own interface
   review even if it dominates.
5. Price additional guarantees separately. In the [retirement study](../0.40/RETIREMENT_COSTS.md)
   a successor absence proof added 1,234 cycles. With the proof held
   fixed, an optimization saved 189. Removing the proof is ineligible.
   The [comparison tests](../../../crates/cellscript-tools/src/abstraction_evidence/comparison.rs)
   also reject a simulated 10,000-cycle saving with a lost obligation.

The companion vector covers successful transaction and group cycles,
instructions, text and ELF bytes, frame and call-chain bytes, observed
stack and touched pages, transaction and witness bytes, and occupied
capacity of code, inputs and outputs. Read calls, copies and syscalls as
attribution. Check deployment, planner, compiler, verifier and signing
cost separately. Do not add across these scopes or convert them into
one score. The 66 matched paths yield 14 comparisons, with eight mixed
and six regressions across the two configurations. Both public type
and implementation stay unchanged. No regression was waived.

## Controls and automatic lowering

| Choice | Test against the measured choices | Decision |
| --- | --- | --- |
| Unified default | Rollover and settlement erase. A bounded expansion for two wrapper sites changes no observed result. | Keep automatic, conservative admission and diagnostics. |
| Cycles or deployment size | Minimizing success cycles picks direct for all three widths. Minimizing ELF picks flat. At the flat 17 B footprint a direct result needs 96 B of extra room. The quote also raises two rejection costs. | A preference cannot supply missing budget or semantic authority. Preserve both explicit choices. |
| Local inline or retain hint | The diagnostic retained form of the 17 B direct result takes 4,942 populated cycles against 4,818 under standard optimization. Disabling all passes changes several decisions. The isolated threshold trial leaves two calls. | No demonstrated marginal value for a hint. Do not infer a causal inline saving from all-pass isolation. |
| Explicit formulation | A protocol may require fixed wire bytes, a particular failure order, an existing type or deployment, or a checked projection. | Keep explicit code under the same independent checks. |

These are counterfactual selections on the same observations. No profile
was silently applied. As precedents, [Rust inline attributes](https://doc.rust-lang.org/stable/reference/attributes/codegen.html)
provide local advice, [rustc codegen options](https://doc.rust-lang.org/stable/rustc/codegen-options/)
provide optimization objectives and [LLVM remarks](https://llvm.org/docs/Remarks.html)
separate explanation from control. The last approach is useful here.
The source-only native editor reports static obligations and uncertainty.
The native profile compares an internal inlining control. For the
[CLI fixture](../../../tests/cli/abstraction_review.rs) `inc` drops from
one call to zero. Copying its 14 words with the shared definition kept
would add 13 words at the site. The actual whole artifact loses 64 B of
text. The estimate does not model removal of the definition.

The [bounded model](../../../src/abstraction_review/profitability.rs)
records resolved sites, body words, branch and recurrence information,
local call depth, frame and result requirements, and local values live
across a site. Graph queries stop at 65,536 work units or 64 nested calls.
Dynamic frequency, physical register pressure, eliminated materialization
and unproved cycle bounds remain unknown. Failed control analysis leaves
the ordinary lowering unchanged.

### Follow-up ownership

* **Backend, #116 and #117.** Measure work common to both versions first.
  Trial scalar replacement or construction into an existing destination
  only for a proven local use. Keep the ordinary lowering across unknown
  escape, joins, unresolved aliases, multiple live results or an
  unproved branch. Recheck every path including first failures.
* **ABI and checker, #121.** Forward a retained result only after proving
  alignment, exact writable extent, caller ownership, lifetime through
  the last read, disjointness from outgoing arguments, scalar slots,
  shared read caches and every other live result. Project only the
  selected arm. Materialize canonical bytes before escape, encoding,
  commitment or signing. Keep tag checks. Require independent machine
  mutations and a versioned contract for any new ABI.
* **Wire and library maintainers, #149, #150 and #155.** Preserve checked
  owner coordinates, read selection, lexical borrows, error precedence
  and the safe explicit alternative. An isolated reader cannot authorize
  a change to a bridge or financial application.
* **Applications and SDK, #156, #189 and #195.** Remove duplicated
  assignments only when the builder can derive them from verified roles.
  Keep concrete funding, capacity, recipient and signing checks. Treat
  unresolved conflicts conservatively.
* **Policy and tooling, #192.** Reopen tuning only after a reproducible
  gain beyond the automatic default with explicit budgets on several
  real applications. A future version would resolve mandatory ceilings
  first, artifact objective over package default over unified default,
  and apply advisory hints last. Reject incompatible policies and report
  ignored advice deterministically. Pin resolved choices in build and
  cache identities, metadata, sidecars and builders. Review source and
  interface compatibility separately. Require identical code generation
  across assurance modes and renewed deployment and signing review for
  changed identities.

## Reproduction pins

| Item | Value |
| --- | --- |
| Control | `bfaddfe2a1e696ebca5a1a021dd8d658ff23d7c2` |
| Initial compiler, independent checker and tools implementation | `ba48cfcb0b96034bb8c3b2f1c9ceb7447e70ea48` |
| Qualified compiler and tools after the editor fix | `b0232e24eca4fded4c39c5d1e6e3d0f811a3149a` |
| Source contract | 0.40.0-beta.1, Edition 2027, authoring-v18, `cellscript-unified-v1`, `riscv64-elf`, CKB |
| Historical source control | `8accde3445c5aab2b23d61087d78952afb9b4795`, 0.33.0-alpha.2, authoring-v17 |
| Host and LLVM | x86_64-unknown-linux-gnu, rustc 1.97.1 `8bab26f4f68e0e26f0bb7960be334d5b520ea452`, LLVM 22.1.6 |
| Cargo.lock SHA-256 | `f0cd40f21e287d4c3438b32727e35b02cebcad4e62baa042831d5786ed1cb20e` |
| CKB SDK | v5.1.0 `1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce` |
| Node source | `f7fa4436737756f97a24e254f22c13a36316ecea` |
| Finance node binary SHA-256 | `4920513cd602d55393c860a20502a1b20b472a8d5b81d06f63579933585c21bb` |
| NovaSeal | `acbc79ab767f62ce238b90d03425d1bc2438d48b` |
| Companion VM | ckb-testtool 1.1.1, ckb-script 1.1.0, ckb-vm 0.24.14, dev hardforks, tip 0, submit, 10,000,000 group cycles |
| Fixture inventory SHA-256 | `f0c3a485faab11f8baae6285611cb3f34af3950b8caa2530c3379ab18a69b8ef` |

### Original budgets and repeats

The two uninstrumented clean control runs produced v3 SHA-256 values
`e04457b35340e683c84cf5b63b4721b9f568f91413bcdd9ef5692b7803ca7506`
and `f14d679a4735888166bde3866b977ae248d2919a5c286d86be794f676b1a2dd0`.
Both multi-Script reports hash to
`e3b7653104ccf2c90427ff4401e4a56cc91f255b4e25ced51f2ca33560baefd4`.
Six NFT Lock executions differed only in raw and serialized transaction
hashes. A random synthetic input outpoint survived deterministic context
creation. The [fixture](../../../tests/cost_corpus.rs) now supplies a fixed
outpoint. Numerical measurements, exits, limits and the v3 contract stay
unchanged. The RFC's original local rollover, transfer, 17 B returns,
scan and composition numbers all reproduced.

| Matched row | Tx cycles / limit | ELF B / limit | Supplementary Rust cycles / ELF B |
| --- | ---: | ---: | ---: |
| Pool merge | 5854 / 6200 | 2288 / 2600 | 9200 / 2816 |
| Schema roll | 8585 / 9000 | 2224 / 2400 | 10318 / 2760 |
| NFT Lock | 5449 / 5800 | 1968 / 2350 | 6333 / 2304 |

The Rust reference uses `riscv64imac-unknown-none-elf`, size optimization
`z`, thin LTO, one codegen unit and aborting panics. Its lock and strip
digests are in v3. Use the [earlier study](../0.36/ZERO_COST_ABSTRACTION_EVIDENCE.md)
for its four distinct lanes. A Rust measurement is supplementary to
the within-CellScript comparison.

## Qualification

Use [the gate policy](../../CELLSCRIPT_GATE_POLICY.md) and the repository
toolchain. All three integration modes ran at
`b0232e24eca4fded4c39c5d1e6e3d0f811a3149a` in clean checkouts. The later
documentation commit records the tested revision without building a
self-referential identity. Only runs on this pin count for integration.
The earlier runs identified four issues.

1. The original cost fixture generated a fresh synthetic outpoint. The
   deterministic control above explains all changes to execution hashes.
2. The first backend preflight stopped at the business inventory after
   changes to the tracked test sources. Regenerating it at `d2130ec2`
   exposed a separate failure in the four-artifact owner on both CI and
   backend. The original `bfaddfe2` compiler reproduced that failure.
3. Replaying seven suites at `3581626c` (0.40.0-alpha.1) passed all 45
   cases with the original ten snapshots. At `bfaddfe2` (0.40.0-beta.1),
   13 cases failed. Both the unmodified beta and the implementation
   produced the same 24 triples of lowering, source-map and verified-bundle
   identities and the same one protocol bundle hash. Those identities
   include the compiler version. Updating only those 73 values left
   executable and transaction hashes, resource limits and measured
   costs intact. Sixteen focused suites then passed 106 tests, with
   three existing ignored cases. `check-business-corpus --write` refreshed
   the inventory digest to
   `0x11ca6ed0baaf627eab3b1959ff65fe4cb3782edad60f55dc86a0c4d575bea2b3`.
   The inventory still contains 178 files and eight application families.
4. On `50a3e57e` the compiler tests passed, but CI stopped in WASM
   Clippy. Lock hovers only append an analysis in native builds. Removing
   the unused browser mutation preserved the policy fallback. The rebuilt
   compiler passed the [native hover tests](../../../src/lsp/hover_display.rs),
   [optional browser language service regression](../../../crates/cellscript-wasm/src/lib.rs),
   41 WASM tests and the original strict Clippy command. Run the optional
   test with `cargo test --locked -p cellscript-wasm --features wasm,language-service --lib lock_hover_keeps_the_browser_evidence_boundary`.

The host used `RUST_MIN_STACK=33554432`, `CARGO_PROFILE_DEV_DEBUG=0`,
`CARGO_PROFILE_TEST_DEBUG=0` and the workflow's `CARGO_PROFILE_TEST_OPT_LEVEL=1`
for the integration gates. Each checkout had its own build and fixture
directories. CLI and iCKB remained serial within each run. Local CI used
an isolated loopback PostgreSQL 18.7 instance with pgcrypto, Node
22.23.2 and the locked website and service manifests. Hosted CI uses
PostgreSQL 17. This ledger reports local exits. Two earlier processes
on this pin ended with signal 15 during the concentrated pool suite.
We discarded their outputs and restarted both full commands in
independent local services with fresh report generation.

| Command | Exit | Scope |
| --- | ---: | --- |
| `./scripts/cellscript_gate.sh commit` | 0 | Implementation, fixture updates, hover fix and documentation, each with focused validation |
| `./scripts/cellscript_gate.sh dev` | 0 | Workspace, checker, VM and simulator checks. Quick syntax audit accepted 87 and rejected 49 as expected. |
| `./scripts/cellscript_gate.sh backend` | 0 | Compiler and independent checker, both scenario backends, full syntax audit, stateful CKB cases and counter node. |
| `./scripts/cellscript_gate.sh ci` | 0 | Full compiler and workspace suites, Clippy, scenarios, syntax, offline packaging, Registry and website. |

The Registry API passed 215 tests with eight conditional skips. The
PostgreSQL migration cases ran. Cargo reported a nonfatal permission
warning while cleaning an existing checkout in the global cache. The
runs left that checkout alone.

The full syntax audit generated 158 cases. It accepted 100 and rejected
58 with no unexpected result. The stateful backend check rebuilt CKB
from the clean source pin. The local receipt records all 43 actions,
17 valid and 17 invalid Lock spends, including cycle, occupied capacity
and transaction size measurements for the 43 actions and 17 Locks.
The harness exercised the transactions. It checked public builder
contracts separately. The signed builder comparison below uses its own
node. The explicitly selected counter-node test also passed.

| Stateful backend evidence | SHA-256 |
| --- | --- |
| Rebuilt CKB executable | `a8930877ae7eaef3783afa64b6aefc9d9f2732e644207840758c50f4fddd82e2` |
| `ckb-cellscript-acceptance-report.json` | `0d115f5cef25d4ebe6881d686d9906df64ca11c8e7c3d62382b58e88944c0c25` |

### Evidence identities

For either `backend` or `ci` replace `MODE` in the following output names
under `target/cellscript-cost/`. The companion digest takes consecutive
file bytes in the order `quotes`, `results`, `rollover`, `scans`,
`transfer` and `decisions`. Each family also carries its own input and
observation digests.

| File or group | SHA-256 |
| --- | --- |
| `cost-corpus-report-MODE.json` | `3921f62cb683f4190a3a717367be204d8d8b17a438cd33cdb9c8b9db28cb8ed1` |
| `multi-script-cost-report-MODE.json` | `afc3e3a45c0c98bb405cfec559ffe0177106806aa1948a26f999fb3555a3d765` |
| `abstractions-MODE/*.json` in the order above | `5eb3f154e5c79fba7eb53357880ee79013be2b630e837c3413f0dd916789ca93` |

Two separate checkouts produced identical bytes for each of these
eight files. Each validator reconciled all 136 samples. The 14 decisions
were identical to the implementation run. All 1,830 executions, the
three matched, 18 growth, 41 expanded and nine scalar rows and all six
multi-Script rows matched that run. Against the earlier control only
the six NFT transaction identities described above differed. No row or
budget was removed.

| Family | Rows | Embedded observation SHA-256 |
| --- | ---: | --- |
| quotes | 36 | `0ccb16594a0d4950448cbbc24a20d49f2cf4395d5af6875340ee9c95c4d71c2d` |
| results | 72 | `33f54bd373c218041184c7b08f8289c6dc45528013a51ac5abd8ba0ae9417f87` |
| rollover | 6 | `8e2e3ca6c4da46ecd8594d6c990e0dd0c5011b3b57c3f0cf782a99191537feb5` |
| scans | 10 | `729eb6083140501ef25c6e7e7275961b02d71ce7aaacda42cbed273626a7dade` |
| transfer | 12 | `38457c635709becd80336241743a91562d86e8127631c3159a03de62e37e506d` |

The [gate](../../../scripts/cellscript_gate.sh) first invalidates all
outputs, runs the owners once and validates afterwards. To repeat the
read-only checks and regenerate the decision record, use the same paths
and source revision.

```sh
mode=backend
root="$PWD/target/cellscript-cost"
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- \
  --root "$PWD" check-cost-evidence "$root/cost-corpus-report-$mode.json" \
  "$root/multi-script-cost-report-$mode.json" --abstractions "$root/abstractions-$mode"
```

Independent negative runs on copies of the implementation and clean
CI reports returned 1 on each of twelve edits. They removed a failure, duplicated
a case, left an old digest, changed version, revision, inventory or VM
configuration, removed the bound or the successful transaction total,
invented a rejection total, changed the ELF identity or changed the exit.
All edits except the stale digest had a fresh checksum. The complete
input returned 0 before and after the edits. The [stale witness](../../../tests/zero_cost_abstractions/sum_results.rs)
also fails after recomputing the outer checksum. The [gate sentinel test](../../../tests/cost_toolchain.rs)
exercises the absence of fresh outputs.

### External validation

The [measurement record](ABSTRACTION_MEASUREMENTS.md#unrelated-applications)
gives the 69-entry replay and the [signed workflow](../../../examples/ckb-sdk-builder/README.md#partial-fill-review)
describes the paired local node runs. Use the complete reference lane
with the same compiler, builder executable, CKB binary, SDK and source
tree in both modes. Build and copy all binaries before starting to avoid
a Cargo relink between lanes. The two run directories must be fresh.

```sh
for mode in compiled independent; do
  "$bin/finance_node" --ckb-repo "$CELLSCRIPT_CKB_REPO" --ckb-bin "$CKB_BIN" \
    --cellc "$bin/cellc" --lane complete --profile reference \
    --artifact-assurance "$mode" --run-dir "$out/$mode"
done
"$bin/cellscript-tools" --root "$PWD" check-finance-solvency \
  "$out/compiled" "$out/independent" --cellc "$bin/cellc" --output "$out/solvency.json"
```

| Local artifact | SHA-256 |
| --- | --- |
| Baseline `cellc` | `1b0791057069151f73cae694bd47fee766dd9727cbc4f9c046fbd4bcc98e8420` |
| Candidate `cellc` | `b84e4855c1f1a8bbb39cf1d1472ce8c571cdb10699f49ebf1c5132c0bc883751` |
| `finance_node` | `a22ab4e0334660d6de18ccb445eb6126ac5091a21322ec2f99b38780e593513f` |
| `cellscript-tools` | `d47fb3d1b6b3ea7b3baa8bb45118e9962b086828c0fdbb24d4875a96a6fc622e` |
| Compiled report | `23d5d59459f8133defdc45625a607be7cc4d72f32a4d2a3c36c22ea4d340a45e` |
| Independent report | `7022d88b3fcfaba0a4b45de92782fc397cc08dcedbf238e57aa2cb539178ee6b` |
| Paired solvency report | `78bfff11c857d80bf825189c3beef9d7c0b7d4be8f9181ea50d580be35c91f5f` |

The paired runs exited 0 at `ba48cfcb`, `d2130ec2`, `50a3e57e` and
`b0232e24`. The first three used the same host binaries. The table
identifies the fourth pair, rebuilt after the editor fix. The compiler,
tools and builder binary hashes changed on rebuilding. The protocol
ELFs, business sources and signed bytes were stable. Each mode produced
68 case records. Comparing the same mode across runs found identical
transaction hashes. The solvency verifier matched 57 state steps, three
rejection records, 18 ordinary Recipe postings, 31 frozen-source replays
and 10 independently verified ELFs. The ordinary Recipe oracle digest
was `0xa0c2aa8b528298057a753ef3b1ceed049ca6b8ac9560993bb3b39c38d532eca5`
in all four runs. Each of the three partial fills had identical inputs, signed
bytes, credits, group members, measured cycles and rejection outcomes
across all ten lanes including the instrumented compiler baseline.

The release and release-quick modes, external deployment, unrestricted
protocol equivalence, future liquidity and production performance remain
outside this branch decision. Raw local files include environment and
timing data. Their hashes identify these runs. Only the specified deterministic
observations must match across repeats.

## Acceptance by issue

The identifiers below follow the order of the issues. Follow the
[measurements](ABSTRACTION_MEASUREMENTS.md) for the actual path values,
including regressions and unavailable totals. A checked item records a
completed test or policy decision. It does not promote an experimental
lowering or authorize deployment.

### Issue 192

- [x] **192.1** Freeze the positive and negative [historical controls](ABSTRACTION_MEASUREMENTS.md#historical-pins), including the real quote regression, both bridge overlays, the independent Nervina frame result and unused-wrapper control.
- [x] **192.2** Attribute the [retained calls and copies](ABSTRACTION_MEASUREMENTS.md#attribution-and-trial) and bound the experiment. Revert to the same lowering on insufficient evidence. Keep destination forwarding a hypothesis.
- [x] **192.3** Match the [wide paths](ABSTRACTION_MEASUREMENTS.md#two-live-results), [quote expectations](ABSTRACTION_MEASUREMENTS.md#concentrated-liquidity), [Wire View and collection controls](ABSTRACTION_MEASUREMENTS.md#wire-and-collection-controls) under standard and internal diagnostic configurations.
- [x] **192.4** Recheck [ABI widths, forwarding and survival](../../../tests/value_return_abi.rs), [machine contracts](../../../tests/artifact_checker.rs), [resource disposition](../../../tests/authoring_replace.rs) and [order authority](../../../tests/finance_orders.rs). No assurance downgrade.
- [x] **192.5** Compare automatic selection, bounded objectives, advice and explicit code [on the same cases](#controls-and-automatic-lowering). Keep the public tuning surface closed.
- [x] **192.6** Publish the [cost and admission rule](#decision-procedure), residuals and versioning requirements. A faster path cannot cancel a more expensive rejection.
- [x] **192.7** Compare [69 rebuilt entries, builders and group executions](ABSTRACTION_MEASUREMENTS.md#unrelated-applications), both assurance modes, tooling and resource ceilings. Keep the requested v17 control frozen. The development branch keeps its inherited v18 contract.

### Issue 195, step 1 — freeze

- [x] **1.1** Reproduce erasure, representation, scale and composition twice at the same clean qualification pin. Account separately for the six historical outpoint differences.
- [x] **1.2** Check all 3 matched, 18 growth, 41 expanded, 9 scalar and 6 multi-Script cases. Bind the new [inventory](../../../tests/fixtures/cost_corpus/abstractions.json) to inputs and deployment hashes. Digest each observation set.
- [x] **1.3** Reject missing, duplicate, stale, incompatible and incomplete inputs with [producer mutations](../../../tests/abstraction_review.rs) and [independent validation](../../../crates/cellscript-tools/src/abstraction_evidence.rs). Require unavailable totals on rejected transactions.

### Step 2 — semantics

- [x] **2.1** Require identical rollover and settlement ELF, verify the helper calls disappear and run both rollover forms on 7 → 8, 7 → 7 and 7 → 9.
- [x] **2.2** Check [both transfer forms](ABSTRACTION_MEASUREMENTS.md#successors) on all six recipient and amount combinations. Record first failure separately from byte identity.
- [x] **2.3** Reject an omitted envelope treatment and double disposition. Preserve an implicit added field and catch a misbinding with identical feature names.
- [x] **2.4** Match observable bytes, two live results, empty, populated and wrong expectations for three widths. Separate valid zero and rejection across 72 linked and 36 quote observations.

### Step 3 — scale and report

- [x] **3.1** Run [ten scan rows](ABSTRACTION_MEASUREMENTS.md#bounds-and-cardinality) with a constant bound or constant input count, including zero inputs, excess, short final data and early and late zero amounts.
- [x] **3.2** Reconcile every guest interval and scheduler charge, report position and termination and count shared observations once. Test evidence kinds independently.
- [x] **3.3** Verify all 30 width-32 selections at 1, 2, 4 and 8 actions with 137 B witness and keep the original bound-16 ceilings.
- [x] **3.4** Compare [cold and warm builds](../../../tests/cli/abstraction_review.rs) and assurance modes including sidecars and build identity. Check missing samples, stale witness and [native editor evidence limits](../../../src/abstraction_review.rs).

### Step 4 — composition

- [x] **4.1** Trace the [partial fill roles](ABSTRACTION_MEASUREMENTS.md#signed-partial-fill) to enforcing groups and external assumptions. Count the ten repeated assignments in each builder.
- [x] **4.2** Match packed bytes, dependencies, witnesses, signing, group membership, cycles, capacity and ledger credits. Separate [planner and SDK observations](ABSTRACTION_MEASUREMENTS.md#host-and-planner-cost).
- [x] **4.3** Identify the rejecting layer for all seven mutations, including the competing cancellation. Verify shared reads, alias conflicts, disjoint and unresolved scheduling.
- [x] **4.4** Reconcile the [five-group total](ABSTRACTION_MEASUREMENTS.md#local-multi-script-transaction) and keep independent group evidence for the five rejected transactions. Separate the three evidence scopes.

### Step 5 — measured decision

- [x] **5.1** Publish per-path differences, the trial patch, the non-user and the same-edition controls. All 136 trial rows match. Retain the default.
- [x] **5.2** Exercise parity, improvement, trade-off, regression, missing evidence, changed semantics, new guarantees and budget failure [in the comparator](../../../crates/cellscript-tools/src/abstraction_evidence/comparison.rs).
- [x] **5.3** Preserve the current lowering and machine contract. Recheck independent ABI, ownership, effect and failure-order controls. No new machine instruction or encoding requires admission.

### Step 6 — qualification

- [x] **6.1** Record the [clean gate runs](#qualification), report identities and actual exits. Restrict the conclusion to branch integration.
- [x] **6.2** Invalidate stale outputs, validate after the serial suite, reject wrong schemas, incompatible controls or budgets and lost failures. Ordinary compilation adds no runtime dependency.
- [x] **6.3** Publish the [native format](../../CELLSCRIPT_ABSTRACTION_REVIEW.md), examples, [gate policy](../../CELLSCRIPT_GATE_POLICY.md), findings, limitations and [follow-up owners](#follow-up-ownership). Keep raw reports under `target/`.
