# Automatic profiling and resource selection on 0.42

The [first review](ABSTRACTION_ACCEPTANCE.md) qualified the explanation
and the matched corpus. This follow-up enables automatic selection for
[eligible scalar expressions and shared leaves](../../CELLSCRIPT_COMPILATION_POLICY.md#automatic-resource-selection).
The native [measurement interface](../../CELLSCRIPT_ABSTRACTION_REVIEW.md#measure-one-entry)
is opt-in. An ordinary build never consumes an observation file.

The comparison starts from `b0232e24eca4fded4c39c5d1e6e3d0f811a3149a`.
The next commit `0e8905c1` records its results. The implementation is
`1e17286e67f6b3d397f36303b335cdf980cb330a`. The regression test in
`4f70c3b2` and the fixture and consumer changes in `08fc7faa` precede
the tested revision `084d8b517e9b60566067f2b1c7a5819d0096e5ed`.
This final change updates only CKB acceptance recipe identities.
The version, language, public ABI and `cellscript-unified-v1` policy
stay fixed. Regenerate artifacts, metadata, deployment identities and
builders together. An unchanged ABI does not imply an unchanged ELF.

## Acceptance of native profiling

- [x] **Collect real executions.** The [local runner](../../../src/abstraction_review/vm.rs)
  verifies the transaction, schedules the chosen Type or Lock group and
  checks a second instruction-level run. The profile records the deployed
  ELF, transaction, resolved inputs, configuration and input inventory.
  A rejected group has an exit and a group cost. Its transaction cost is null.
- [x] **Explain the cost.** Exclusive owner, wrapper and unmapped instruction
  and syscall costs plus the scheduler/loading remainder reconcile to each
  group total. At 16 inputs the numbers are 36,984 + 27 + 505 + 281 =
  37,797 cycles. The IR estimate stays 132. The declared scan permits 16
  elements and 17 probes. Static stack and measured peak are both 7,168 B.
  No static cycle bound or deployment sample is inferred.
- [x] **Separate scale and outcome.** On the six successful scan sizes
  0, 1, 2, 4, 8 and 16 the group cost was `1381 + 2276 × n` cycles and
  the probe count was `n + 1`. The 16-input zero-first and zero-last cases
  both exited 5 at 3,072 and 37,212 cycles. Truncating the last item exited
  4 at 35,496. A seventeenth item exited 21 at 37,765. Each failure has
  a separate series. These are observations within the sample.
- [x] **Report trends without extrapolation.** [Growth tests](../../../src/abstraction_review/growth.rs)
  exercise exact signed adjacent slopes, constant and linear series,
  changes of direction, insufficient points and duplicate sizes. Missing
  measurements stay unavailable. Large negative deltas remain exact.
- [x] **Preserve provenance.** Three runs of each of the six commands below
  produced byte-identical JSON per command. The 34 local cases and eight
  supplied rows are separate. The 16-input successful group cost matches
  the supplied row. Transaction totals differ at 39,904 and 38,379 cycles
  because the local testtool lock and historical compiled lock differ.
- [x] **Check input and failure boundaries.** Explicit fixtures at sizes
  1, 2, 3 and 4 produced exits 0, 0, 0 and 21. The Lock sweep produced
  5, 5, 0 and 5. [CLI tests](../../../tests/cli/abstraction_review.rs)
  reject fabricated costs, bad exits, invalid axes, ambiguous sweeps,
  incompatible assurance and competing input sources. Build products,
  package locks and the normal compilation cache remain separate.

## Acceptance of automatic decisions

- [x] **Establish legality first.** The [planner](../../../src/codegen/selection.rs)
  checks the operand domain, constant, available registers and checker
  contract. The tests cover every bit position, zero and dynamic divisor
  exclusions, signed immediate boundaries and invalid substitutions.
  The [differential suite](../../../tests/abstraction_review.rs) executed
  15 operator/literal pairs × five inputs × correct and incorrect answers ×
  two independently checked artifacts. All 300 results matched the
  independent arithmetic oracle.
- [x] **Enforce independent ceilings.** The pass compares modeled cycles,
  text bytes, temporary registers and branches. Each is a hard ceiling.
  At least one must improve. Equal costs keep the incumbent. Multiplication
  by 9 saves four modeled cycles at equal size. For 10, three modeled
  cycles would be saved at the expense of four extra bytes. The compiler
  keeps the multiply and shows the trade-off.
- [x] **Change ordinary compilation.** Both assurance modes emit the
  same executable. The opt-in measurement and ordinary review select the
  same artifact. The arithmetic example selects three sites and retains
  one. The shared example removes 20 direct calls. Ineligible helpers
  retain the original admission rules. Cache generation 403 separates
  previous products.
- [x] **Replay the control.** Only resource selection is disabled for
  this comparison. The [matcher](../../../src/abstraction_review/vm/comparison.rs)
  checks source, interface, target, entry contract, obligations, effects,
  fixture identity, VM configuration and exits. It retains both full
  identities, including any differences in private calls. Both control
  artifacts matched the earlier compiler. The rows below use `x = 1`.
  All eight inputs per program improved in group cycles. Arithmetic saved
  12 or 82 cycles. The shared case saved 1,281 even on rejection.

| Example | Group cycles | Transaction cycles | ELF bytes | Peak stack bytes |
| --- | ---: | ---: | ---: | ---: |
| [Arithmetic](../../../tests/fixtures/profile_resource_selection.cell) | 2,010 → 1,928 | 4,117 → 4,035 | 1,592 → 1,560 | 5,408 → 5,408 |
| [Shared leaf](../../../tests/fixtures/profile_shared_leaf.cell) | 3,234 → 1,953 | 5,341 → 4,060 | 1,768 → 1,608 | 5,440 → 5,408 |

Neither example increased a measured coordinate. Per-syscall counts,
transaction and witness sizes, guest pages, input and output occupied
capacity were unchanged. Static stack fell by 32 B for the shared leaf.
Its maximum single frame did not change.

The first backend run exposed a [test](../../../src/compile_pipeline/tests/lifecycle.rs)
that required a multiply for `amount * 2`. The test now checks the shift
and the original multiply in their respective builds before the field
comparison. Local fixtures using 0, 1, 23, 2^63 and the largest u64 checked
the wrapped result and that result plus one. The ten exits remained 0
or 3 as expected. Each run saved six group cycles.

## Reproduction

Use the default native build from the repository root. After the backend
gate, the following commands exercise the six repeatability cases. Place
the edited scan alone in a temporary directory so unrelated modules cannot
participate in resolution.

```sh
cargo build --locked -p cellscript --bin cellc
cellc=target/debug/cellc
dir=$(mktemp -d)
sed 's/BoundedCellSet<Token, 3>/BoundedCellSet<Token, 16>/' tests/fixtures/bounded_group_input.cell > "$dir/scan.cell"
values=x=0,1,2,4,16,17,33,18446744073709551615
"$cellc" profile "$dir/scan.cell" --measure --entry verify --json
"$cellc" profile tests/fixtures/bounded_group_input.cell --fixtures tests/fixtures/profile_group_inputs.json --json
"$cellc" profile tests/fixtures/capability_anchor_authorization.cell --entry lock:authorize --sweep credential=0,1,42,43 --json
"$cellc" profile tests/fixtures/profile_resource_selection.cell --sweep "$values" --json
"$cellc" profile tests/fixtures/profile_shared_leaf.cell --sweep "$values" --json
"$cellc" profile "$dir/scan.cell" --abstractions --entry verify --observations target/cellscript-cost/abstractions-backend/scans.json --json
```

## Independent application check

The [translation pins](../../../tests/support/translation/translations.json)
cover 20 projects, 39 Actions and 30 Locks. Extract each translation
revision and use the driver's `research/checked-v17/entries.json` to
select the entry. Retarget only the extracted compiler requirement to
`=0.40.0-beta.1` and regenerate its package lock. Use the same paths on
each run. For both `compiled` and `independent` build RISC-V ELF with
the CKB profile, verify sources with `--deny-fail-closed`, generate the
TypeScript builder and run its offline tests.

- [x] All 138 builds per compiler passed verification. Each compiler's
  generated SDK suites passed 960 tests, with zero failures and 696
  skips. Public interfaces, effects, selectors, proof plans, frame
  records and repinned lock digests matched across both compilers.
- [x] Counting each entry once, 37 ELF files matched byte for byte,
  12 changed at equal size and 20 shrank. The aggregate reduction was
  1,664 ELF bytes and 1,076 text bytes. Differences in the generated
  SDK files were limited to artifact and evidence identities, constraint
  digests and the corresponding size, layout and capacity fields.
- [x] For each of the 32 changed entries, `profile --measure` reproduced
  both artifact identities and exercised one generated input. All 32
  retained their exits and saved between 1 and 61 group cycles. Of these
  paths, two succeeded and 30 rejected. Sixteen reports returned
  `dominates`. Sixteen returned `incomplete` because the static stack
  bound was unavailable. Observed peak stack and maximum frame sizes
  were unchanged. These probes do not establish application equivalence
  or successful-path coverage for rejected inputs.

## Frozen costs and fixture review

The [measurement source list](../../../tests/fixtures/cost_corpus/measurement_sources.json)
names the previous 24 inputs plus the four shared VM measurement files.
The reporter hashes each file. The consumer checks exact membership and
the digest format. Substituting an arbitrary filename at equal cardinality
fails the [consumer regression](../../../crates/cellscript-tools/src/cost_evidence.rs).
The original count-only check stopped the first focused validation.
The six library, tool and verifier consumers that used the earlier
native defaults now request that same feature set explicitly. This
resolved a Registry verifier lock mismatch. No dependency pin changed.

The independent validator then rejected the previous quote fingerprint.
Both builds of the [linked application](../../../tests/zero_cost_abstractions/sum_results.rs)
keep the same source identity, entry contract, typed semantics, interface,
membership, witnesses, input data, verdicts and policy. Replacing only
the second code dependency OutPoint and the output Type code hash makes
each pair of packed transactions byte-identical. The 18 all-passes-off
rows match in full. No budget changed.

| Quote inventory | SHA-256 |
| --- | --- |
| Previous | `295c715d5de20395bab1b843a5cd2ec6de693c0960e573cdb94c1922a374afa2` |
| Selected | `ba2f1b984143beeb938dbcf8a58a6708b0cdd89dce646ce14d7060b22fcabc1e` |

For each representation, the nine standard paths saved 14, 1, 14, 1, 1,
14, 14, 14 and 14 group cycles in fixture order. The first five succeeded.
Both text sections shrank by four bytes. The flat ELF stayed the same
size and the tagged ELF shrank by eight bytes. No stack, page, syscall,
witness or transaction size measure increased. The local machine choice
does not authorize substitution of a public type.

## Pinned CKB node

The first node preflight stopped at the old `seed_pool` identity.
Comparing both sets of 69 generated executables identified two changed
business entries and their two bundled forms. The other 58 Action and
Lock entries matched byte for byte. For both affected business entries
the public interface, source, typed semantics and obligations matched.
The [recipe update](../../../crates/cellscript-tools/fixtures/ckb_acceptance/transactions-v0.23.json)
changes exactly two artifact references, four dependency references and
six Data2 code hashes. The old full Script hashes were absent from the
recipe payloads. Inputs, witnesses, business values, transaction labels
and rejection expectations in the recipe stayed fixed.

A separate local run of `./scripts/cellscript_ckb_stateful_scenarios.sh`
rebuilt CKB from the pinned checkout. It passed 43 Actions, 17 valid and
17 invalid Lock spends, and 26 stateful scenarios with 46 committed steps.
The two actions below also ran as the first steps of the corresponding
stateful scenarios. The table compares whole-transaction dry runs on
local nodes. The profile microbenchmarks use a different harness.

| Action | Transaction cycles | Deployed ELF bytes | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: | ---: |
| `amm_pool.cell:seed_pool` | 16,522 → 16,376 | 5,000 → 4,976 | 773 | 62 |
| `launch.cell:launch_token` | 35,613 → 35,187 | 12,592 → 12,568 | 1,882 | 254 |

The other 41 Action and 17 Lock measurements had identical cycle counts.
The first 46-step replay changed cycles only on the same two actions.
Packed transaction sizes, witness sizes and output occupied capacity
matched across the measured cases. The local harness rebalances change
outputs against live funding. One Action and two stateful steps differed
in that amount. The two improved actions retained all output capacities.
These transactions came from the acceptance harness. The public builder
contracts were checked separately.

## Cross-gate reproduction

- [x] All 1,830 execution records, 3 matched cases, 18 growth cases,
  41 expanded cases, 9 scalar cases and 6 multi-Script rows matched
  the earlier baseline. Both gates independently reconciled 136
  observations. The 118 rows outside the changed quote paths matched
  in full. The 14 decisions remained eight trade-offs and six regressions
  when comparing the alternative source representations. These verdicts
  concern the alternatives under review. No compiler regression was waived.
- [x] Only the standard quote comparison changed its recorded differences.
  Relative to flat, tagged now saves 144 ELF bytes, previously 136.
  The same two rejections still require 164 and 167 extra cycles.
  The compiler keeps the declared types.
- [x] All eight output files from `backend` matched their `ci` counterparts
  byte for byte. The third digest below covers the exact file bytes in
  order, without separators. See the [gate](../../../scripts/cellscript_gate.sh)
  for output locations and invalidation before the full suite.

| Output | SHA-256 |
| --- | --- |
| Cost corpus | `baa32b7ec6ce02a3de469b019f16e14306218359c54a4e3b358d902ca951424d` |
| Multi-Script | `1cc3de7e59c6d02763c595f84ae71f33fff30ce6ed42d3851e229bc0c08c64eb` |
| Quotes, results, rollover, scans, transfer, decisions | `40b0ee50c03991911855959113516319d1176322efd4d4168ee12f26d1d08508` |

## Qualification

The [gate policy](../../CELLSCRIPT_GATE_POLICY.md) applies. Separate clean
checkouts used the pinned Rust 1.97.1 toolchain, `RUST_MIN_STACK=33554432`,
`CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0` and
`CARGO_PROFILE_TEST_OPT_LEVEL=1` for integration. CLI and iCKB tests
ran serially in each checkout. Local CI used Node 22.23.2 and PostgreSQL
18.7 with pgcrypto on loopback. Hosted CI specifies PostgreSQL 17.
Cargo reported a nonfatal permission warning during cleanup of an existing
global cache checkout. Its files were left alone.

- [x] The normal CLI and JSON views agreed on measured cases. A CLI-only
  build still reported three selections for the arithmetic fixture.
  Its measurement request failed with the missing `profile-vm` diagnostic.
  The WASM-only library and the `wasm32-unknown-unknown` browser target
  passed locked checks.
- [x] All 129 regular zero-cost abstraction tests passed. The separately
  selected `report_abstraction_measurements` test also passed.
  The four cost evidence tests and tools Clippy passed.
- [x] A second pinned node run in the backend gate reproduced the two
  cycle savings. Its acceptance report SHA-256 was
  `4633ce36a7b4a37f0a61f6116ad7daf932a6d57d4e7a63d0308b4770adc6be24`.

| Local gate command | Exit | Coverage |
| --- | ---: | --- |
| `./scripts/cellscript_gate.sh commit` | 0 | Staged changes, source and documentation checks, formatting and affected package checks |
| `./scripts/cellscript_gate.sh dev` | 0 | Workspace and scenarios, 87 syntax cases accepted and 49 rejected as expected |
| `./scripts/cellscript_gate.sh backend` | 0 | Compiler and independent checker, 100 syntax cases accepted and 58 rejected as expected, stateful node and explicit counter-node test |
| `./scripts/cellscript_gate.sh ci` | 0 | Workspace tests, Clippy, scenarios, syntax, offline packaging, Registry and website |

The ledger is a documentation-only follow-up to the tested source.
The result qualifies the 0.42 branch locally. Hosted CI, release gates,
public deployment, arbitrary multi-group profiling, child VM profiling
and a universal cycle upper bound are outside this acceptance.
