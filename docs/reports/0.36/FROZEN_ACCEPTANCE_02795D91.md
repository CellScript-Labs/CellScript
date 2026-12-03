# Frozen 0.36 acceptance candidate

This record reconciles the evidence for
[#85](https://github.com/CellScript-Labs/CellScript/issues/85) and
[#86](https://github.com/CellScript-Labs/CellScript/issues/86) and binds the
integration observations for [#96](https://github.com/CellScript-Labs/CellScript/issues/96),
[#97](https://github.com/CellScript-Labs/CellScript/issues/97) and
[#103](https://github.com/CellScript-Labs/CellScript/issues/103) to a common
candidate. The repository branch is `0.36`, and Cargo identifies this source
as `0.33.0-alpha.2`.

## Frozen inputs

| Input | Identity |
| --- | --- |
| CellScript | [`02795d91efc109cfe7394f8e3f124e52ee54f661`](https://github.com/CellScript-Labs/CellScript/commit/02795d91efc109cfe7394f8e3f124e52ee54f661) |
| Root Git tree | `ac04fdcae0a39f0e47dd84b21a6b7b7d396fa414` |
| Git tree inventory SHA-256 | `77bffa2ffa4008e2dea88523b3de172d1d20c3e9942d7c7160c12cd9feea2cab` |
| Website | [`2729ea19b128ba3371fade4e2ce505b1cf5c6ee2`](https://github.com/CellScript-Labs/cellscript-website/commit/2729ea19b128ba3371fade4e2ce505b1cf5c6ee2) |
| Editor | [`062781add37d44a4608f6d4a8adabd7cf869d145`](https://github.com/CellScript-Labs/cellscript-vscode/commit/062781add37d44a4608f6d4a8adabd7cf869d145) |
| iCKB benchmarks | [`b1fa21befa76b9958cbd937c0bee6d5a45ac437a`](https://github.com/CellScript-Labs/cellscript-ickb-equivalence/commit/b1fa21befa76b9958cbd937c0bee6d5a45ac437a) |
| NovaSeal independent checkout | [`611b104f3b9a5749e6247c6c6cd2f79ecb265a4c`](https://github.com/CellScript-Labs/NovaSeal/commit/611b104f3b9a5749e6247c6c6cd2f79ecb265a4c) |
| Clean CKB SDK v5.1.0 checkout | [`1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce`](https://github.com/nervosnetwork/ckb-sdk-rust/commit/1fbf3d4c9b35ef90bdb9e6621a8d26edde6325ce) |
| CKB source pin | [`f7fa4436737756f97a24e254f22c13a36316ecea`](https://github.com/nervosnetwork/ckb/commit/f7fa4436737756f97a24e254f22c13a36316ecea) |
| Evolving DOB gitlink | `d4fbb963e64d5810bf132a2bed6cb56cbf8217bf`, unavailable from the configured origin |

The inventory is the byte stream emitted by
`git ls-tree -r --full-tree 02795d91efc109cfe7394f8e3f124e52ee54f661`.
The browser build uses a second checkout of the same candidate and website pin
so the shared run reads the committed bundle. Test runs use Rust 1.97.1, Node
22.23.2, a disposable local PostgreSQL 17 and Cargo test optimization level 1
with incremental compilation disabled. The prior SDK working tree was dirty,
so the frozen worktree uses the clean v5.1.0 tag. The Evolving DOB checkout was
left uninitialized after Git rejected the exact object and GitHub's direct commit
lookup returned no commit. A recursive public checkout remains blocked at this
gitlink. The initialized dependencies above retain their recorded identities.

## P0 evidence reconciliation

### #85 effect facts

The compiler and checker agree on three closed dimensions for context reads,
lifecycle and process operations. The [effect contract](../../CELLSCRIPT_EFFECT_CONTRACTS.md),
[compiler inference](../../../src/effects.rs) and
[checker reconstruction](../../../crates/cellscript-artifact-checker/src/effect_facts.rs)
identify distinct owners. The checker uses typed and lowering records for
independent reconstruction. The admitted helper inventory, source bindings and
ordinary source-only declarations have separate evidence obligations. A pruned
callable can carry a bound source signature while its executable effect evidence
is explicitly unavailable.

| Claim | Evidence owner on the frozen candidate | Scope |
| --- | --- | --- |
| Resolution and source substitution | [Binding suite](../../../tests/effect_bindings.rs) | Local and transitive imported calls, qualified owners, and names shared by user functions and runtime helpers |
| Independent reconstruction | [Checker effect tests](../../../tests/artifact_checker/effects.rs) and [checker vocabulary](../../../crates/cellscript-artifact-checker/src/effect_facts.rs) | The unannotated capacity regression, independent agreement, canonical wire fields and bounded fact sets |
| Directional replacement | [Checked interface policy](../../../src/interface.rs) and [authority scope](../../CELLSCRIPT_EFFECT_CONTRACTS.md#directional-replacement-policy) | Component-wise subset checks and required lifecycle obligations |
| Retired syntax and consumers | [Unified compilation tests](../../../tests/unified_compilation.rs), [source contract](../../CELLSCRIPT_SOURCE_CONTRACT.md) and [pinned browser suite](https://github.com/CellScript-Labs/cellscript-website/blob/2729ea19b128ba3371fade4e2ce505b1cf5c6ee2/scripts/test-playground-compiler.mjs) | Current source, typed evidence, and the bounded browser summary |
| Machine and runtime scope | [ABI coverage matrix](../../../crates/cellscript-artifact-checker/docs/RUNTIME_ABI_COVERAGE.md) and the verified [#92 resolution](https://github.com/CellScript-Labs/CellScript/issues/92) | Finite checked helpers and scoped VM effects. Other machine obligations retain their own evidence. |

The exact historical source
[`e5128b7c0cdd9483cf6e33da263f68472313bb02`](https://github.com/CellScript-Labs/CellScript/commit/e5128b7c0cdd9483cf6e33da263f68472313bb02)
is accessible and has tree `7a3578e5072a5312743f87b6160f9aa53c730a34`.
The matching historical [WASM artifact manifest](https://github.com/CellScript-Labs/cellscript-website/blob/6f1fa6eb62813cf3ec22db9f86b3fb6b0f9cf7de/src/data/compiler-artifact.json)
records 1,796,257 raw bytes and 679,052 gzip bytes. Hashing its committed binary
reproduces SHA-256
`939551b17e721182185f3d78728f10bc9f23ed706a1d079f43c2fd0a4db53f8d`.
The earlier browser hashes in #85 describe other snapshots. A review of #85
must bind each outcome to its own source and execution profile.

### #86 source, reports and exclusions

| Evidence in the issue | Audit disposition |
| --- | --- |
| Exact historical source | GitHub returned the full source commit and tree above. The published source can be inspected. |
| Historical 1,879-file manifest, raw gate logs and documentation overlay | The issue records a manifest hash and local receipt paths. Those historical files were unavailable in the inspected workspace and scratch directories. Their earlier recorded results are historical attestations. |
| Later 20-file follow-up | #86 records its delta SHA-256 and focused validation, with CI deliberately omitted at that checkpoint. The frozen candidate has its own inventory, source and test results. |
| Topic dispositions | GitHub records #87–#95 as completed and links scoped evidence for each. The typed-loop V2420 limit remains explicit in #88 and #91. The ABI inventory in #92 retains independent machine-proof limits. |
| Remaining integration work | #96 owns structured identity, #97 owns NovaSeal packaging and proposal validation, and #103 owns the finite C256 closure. Their gate and review outcomes must cite a specific source and profile. |
| Release and external review | #85 retains the maintainer's issue-closure review. #86 retains the separate release decision and matching release evidence. This record supplies an evidence review for those decisions. |

## Shared acceptance coverage

The repository's CI gate owns the full serial compiler suite, standalone checker,
feature-specific NovaSeal validation, WASM, Registry, and website checks. These
owners cover overlapping cases in the dev and backend gates. The distinct backend
node scenarios, separate ignored counter-node acceptance and NovaSeal proposal
checks retain their own commands and outcomes. The
[gate policy](../../CELLSCRIPT_GATE_POLICY.md#gate-modes) defines the named
gates. An individual shared component has only the outcomes recorded below.

### First verification checkpoint

| Owner | Observed result on the frozen input |
| --- | --- |
| Shared CI preflight | Both byte-context child builds matched, followed by workspace formatting and host checks. |
| Shared native tests | Canonical JSON 1 passed, NovaSeal certification package 48 passed, feature-enabled CLI certification 2 passed and compiler library 1,262 passed. The shared process then entered the integration targets. |
| #96 and browser output | The canonical build produced 2,507,848 raw bytes and 936,426 gzip bytes, within 1,500 KiB. All 59 distributed compiler checks passed against the rebuilt bundle. The rebuilt SHA-256 starts with `6cd3e217`. The committed website binary starts with `73b5aae6` and is 15 bytes smaller in both measurements. The committed-bundle equality check failed. |
| #97 proposal Rust tooling | Host verifier suites passed 7, 5 and 7 tests. The RISC-V check and builds and both harness host checks passed. The reproducible verifier is 100,912 bytes with SHA-256 `be66f22507b734c8a432c4c85f0079cc7461caaa92ee3277d50ea8f62ce95ff7`. |
| #97 proposal pin and VM | The verifier pin check rejected the stale legal-review profile source-tree digest in the fixed NovaSeal checkout. Separately, parent Lock ELF admission rejected its nested lifetime PIPE path with V2420. The parent/child harness prerequisite therefore failed before VM execution. |
| #103 C256 | The [bounded machine contract](../../CELLSCRIPT_CHECKER_C256_CLOSURE.md) is inherited from [`c31e3175`](https://github.com/CellScript-Labs/CellScript/commit/c31e31754ac455ea3f071d21efd1ea05af4ec378). The shared artifact-checker integration target was running when this checkpoint was written. |

Native release builds of `cellc` were 58,348,376 bytes by default and
60,151,104 bytes with `novaseal-certification`. The 1,802,728-byte difference
comes from measured executable files. The resolved normal package set grew from
182 to 183, adding only `cellscript-novaseal-certification`. The first build
took 118.024 seconds with an empty target directory. The feature-enabled build
took 83.707 seconds with the previous dependencies cached. The different cache
conditions limit comparison of these two wall-clock observations.

The rebuilt browser SHA-256 is
`6cd3e21755e515ca8863d9e47b12447dc828f3b8c77315f329677cfe51a447af`.
See the [pinned browser build command](https://github.com/CellScript-Labs/cellscript-website/blob/2729ea19b128ba3371fade4e2ce505b1cf5c6ee2/scripts/build-wasm.sh)
and the [committed artifact manifest](https://github.com/CellScript-Labs/cellscript-website/blob/2729ea19b128ba3371fade4e2ce505b1cf5c6ee2/src/data/compiler-artifact.json).
The separate release-byte comparison, proposal pinning and parent-lock checks
remain failed at these exact pins. #96, #97 and #103 retain their outstanding
integration and review requirements.

### Terminal verification

The single shared `ci` run reached the native artifact-checker integration
target and stopped at 285 passed and one failed. All four C256 product-buffer
cases and six effect checks passed in that target. The failed cache-forwarder
fixture used an outdated Lock header, so it generated a call to undeclared
witness variables. Both cache-forwarder tests passed on the follow-up fixture
correction, which also restored the intended repeated reads in the hot case.
The original frozen candidate retains its failed CI result.

On the exact frozen tree, a follow-up run passed 13 effect-binding cases, 47
frozen-interface cases, all requested structured-value and interface inspection
targets, 128 standalone checker cases and 36 WASM host tests. The commit gate
passed. The focused runs leave the complete CI, dev and backend gates open.

The standalone stateful backend scenario stopped because the `token.cell`
`burn` identity differed from the pinned recipe. It produced no production
receipt. The counter-node invocation stopped at preflight because its CKB
checkout environment variable was absent. Its same-candidate production receipt
prerequisite was also unavailable. No counter-node acceptance is recorded.

Completed local logs are retained under `target/frozen-02795d91/evidence/`.
Their SHA-256 values identify the exact output reviewed here.

| Log | SHA-256 |
| --- | --- |
| `browser-rebuild.log` | `4a799b97f53cb4b018561fd6b0f970b966b95f59f6000767dfb3c77b1026df18` |
| `browser-rebuilt-tests.log` | `ad6c34cf939607c33969cd1705894d86b8ebe902cce6d752dbab0b7cf441a30e` |
| `native-profiles.log` | `005f5d2ff0e568a5351197568cd7de063324e23e40ef0ab1ae69bfdd8417b6e8` |
| `novaseal-rust.log` | `2a3b99ab51c9458a4e846b4b4139b62c12b87b6366902117f68d49e3b1cf914d` |
| `novaseal-proposal.log` | `ba946e2b1e8700c8f2d1d4a6914f93794e2b5492f7be1633e71e81abe2e0066e` |
| `novaseal-verifier-pinning.log` | `6cdeb9e149d58d00b2333cc52572d958d95534f7cae5979de3c69bc63e960b2e` |
| `ci.log` | `7f8d50678f8b3452fd1d3ab66d11e28aaf3db0c556cdd08c02f0fae5d4a56466` |
| `remaining-owners.log` | `9b5b259f13ab1df8afe753f68d6301e595e192364893a5a0175ffd499bce4239` |
| `backend-node.log` | `b557681c231d42d60edeb180b11dedc5f0c018a2caf529d07db89854dd04dfcb` |
