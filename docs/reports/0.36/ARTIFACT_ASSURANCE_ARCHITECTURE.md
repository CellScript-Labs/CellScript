# CellScript artefact assurance architecture

The deployment boundary is the exact CKB ELF, its witness and entry ABI, and
the concrete Script and CellDep selected in the transaction. Independent
machine verification can strengthen confidence in those bytes under a defined
policy. It must be a separately requested assurance level. This investigation
starts at the published DeFi roadmap revision
`a5cde47c30733a08a8acc7bf6dc9b90fdc9ec590`. The DeFi worktree stays paused.

## Version-pinned upstream practices

| System and pin | Implementation and transferable practice |
| --- | --- |
| Solidity 0.8.30, `73712a01` | Standard JSON selects ABI, metadata, creation and runtime bytecode, and source maps separately. The compiler records source hashes, settings and a compiler version in metadata. Its CBOR trailer can commit to that metadata, so relevant compilation settings and source paths must be reproduced. `CompilerStack` invokes SMTChecker only under the selected model checker settings or source pragma. It operates on Solidity analysis, with documented limits for assembly and external calls. CellScript can separate requested output products while preserving its CKB VM trailer and binding the exact runtime ABI. [StandardCompiler.cpp](https://github.com/ethereum/solidity/blob/73712a01b2de56d9ad91e3b6936f85c90cb7de36/libsolidity/interface/StandardCompiler.cpp) · [CompilerStack.cpp](https://github.com/ethereum/solidity/blob/73712a01b2de56d9ad91e3b6936f85c90cb7de36/libsolidity/interface/CompilerStack.cpp) · [Metadata](https://docs.soliditylang.org/en/v0.8.30/metadata.html) · [SMTChecker](https://docs.soliditylang.org/en/v0.8.30/smtchecker.html) |
| Aiken 1.1.17, `c3a7fba2` | `build` writes the CIP-0057 blueprint with compiled validators and their interface schemas. The script hash follows the compiled program and Plutus version, including applied parameter changes. `check` has a separate seeded property-test path with bounded success counts. CellScript's corresponding ordinary product is the executable plus versioned, schema-bound witness codecs and Cell interfaces. Test receipts can cite the same executable, concrete transaction and seed. [Build command](https://github.com/aiken-lang/aiken/blob/c3a7fba28232341dd5b3e60854c99a6f2c2a6c77/crates/aiken/src/cmd/build.rs) · [Check command](https://github.com/aiken-lang/aiken/blob/c3a7fba28232341dd5b3e60854c99a6f2c2a6c77/crates/aiken/src/cmd/check.rs) · [Validator blueprint](https://github.com/aiken-lang/aiken/blob/c3a7fba28232341dd5b3e60854c99a6f2c2a6c77/crates/aiken-project/src/blueprint/validator.rs) · [CIP-0057](https://cips.cardano.org/cip/CIP-0057) |
| Daml SDK 3.4.9, `23de527c`, and Canton 3.4.9, `8a897284` | A DAR reader bounds archive entries and locates the primary archive and dependencies. Canton decodes the LF packages and validates the dependency set at upload. Upgrade validation operates on package signatures and checks adjacent versions in the affected vetted lineages. Vetting changes admissibility on the participant topology separately from archive storage. CellScript can keep package and interface compatibility mandatory while treating chain-authorised deployment and verification policy as distinct decisions. Daml-LF is itself a typed target. RISC-V ELF cannot reveal the source interface by decoding its instructions alone. [DAR reader](https://github.com/digital-asset/daml/blob/23de527c8f2b758d07ecf9141a057cfb91b72a33/sdk/daml-lf/archive/src/main/scala/com/digitalasset/daml/lf/archive/GenDarReader.scala) · [LF decoder](https://github.com/digital-asset/daml/blob/23de527c8f2b758d07ecf9141a057cfb91b72a33/sdk/daml-lf/archive/src/main/scala/com/digitalasset/daml/lf/archive/DecodeV2.scala) · [Uploader](https://github.com/digital-asset/canton/blob/8a8972842440f0347569fe90021a63cfdc2e17ec/community/participant/src/main/scala/com/digitalasset/canton/participant/admin/PackageUploader.scala) · [Vetting and upgrade validator](https://github.com/digital-asset/canton/blob/8a8972842440f0347569fe90021a63cfdc2e17ec/community/ledger/ledger-api-core/src/main/scala/com/digitalasset/canton/platform/apiserver/services/admin/PackageUpgradeValidator.scala) |
| CKB source `f7fa4436`, Rust templates `f90b1e2c`, and ckb-testtool 1.1.1, `a63ba9cc` | The template builds RISC-V ELF with a selected Cargo target and flags, separates testing, and can emit checksums. The test tool deploys binary data as a Cell, resolves code by Script hash type, and runs the transaction verifier with a cycle cap. CKB computes Cell data and packed Script hashes in distinct domains of input bytes. A Rust development pipeline can reproduce and test exact code without a compiler certificate. CellScript must retain its own package, compiler, target, source and lock pins even when advanced evidence is absent. [Rust template](https://github.com/nervosnetwork/ckb-script-templates/blob/f90b1e2c52de1e60dc6aca437de8f43d7aed9c14/contract/Makefile) · [CKB hash implementation](https://github.com/nervosnetwork/ckb/blob/f7fa4436737756f97a24e254f22c13a36316ecea/util/gen-types/src/extension/calc_hash.rs) · [Test tool](https://github.com/nervosnetwork/ckb-testtool/blob/a63ba9ccec849c3fe19d0e4dadcafaaf63670d5a/src/context.rs) |

## Evidence inventory and trusted base

| Evidence | Actual check and representation consequence |
| --- | --- |
| Complete ELF, loaded image and compatibility identity | Recompute the exact byte digest and match target, runtime profile and loaded-image rules. Code identity and deployment observations belong in the ordinary contract. The full instruction, stack and effect analysis belongs to independent verification. |
| Typed entries, ABIs, layouts, value/effect facts and provenance | The checker validates typed and nominal relationships and proves selected machine bindings. Erased names, layout intent, borrowed owners and syscalls' semantic domains cannot in general be recovered from the instructions. The mandatory source contract can carry interface ABI facts independently of the internal typed graph. A remote consumer needs a trusted source for either claim. |
| Machine block ranges, ownership and lowering annotations | The loaded byte ranges, terminators, direct branch targets and many reachability facts can be reconstructed under a bounded machine model. Several co-located marks locate type-specific byte obligations, and assembler labels can split machine blocks in ways that executable-only partitioning cannot recover canonically. Keep the current annotations until a successor checker independently demonstrates coverage of every obligation. |
| CFG edges and call graph | The checker checks decoded branch and call targets, physical fallthrough, complete text coverage and stack flow. The same graph also encodes compiler partition and permitted edge distinctions. A reversible encoding preserves all these inputs. Reconstructing the graph from instructions requires preserving every place that currently uses those distinctions. |
| Per-block digest and reachability flag | The digest is recomputable from the already bound ELF and range. Its current check asserts that the per-block declaration is internally consistent with that trusted artifact identity. A reachability walk can recalculate the flag. Both are candidates for elimination under a contract that names the trusted root and independently reconstructs the facts. |
| Fixed result call sites | Per-call setup, exact destination extent, hidden pointer placement, call coverage and receive range are necessary. Repeated frame inventory is the same statement for the whole owner entry. Share it once, then check every machine call against it and its own typed destination. |
| Syscall sites, failure exits, and ProofPlan obligations | A decoder can inventory `ecall` addresses and recognized exit sequences. Buffer extent, source and index domain, cleanup and failure-order intent need a typed contract plus independent dataflow or local machine validation. ProofPlan references carry named coverage and evidence tier. A hash or tier label is insufficient to discharge a proof. |
| Source map | Machine-side ranges and identity are checked. Source location intent and names are compiler inputs. Keep debug mapping optional and separate from any evidence whose soundness depends on typed-to-machine binding. |

Under advanced policy `P`, acceptance is a conjunction of canonical decoding,
bounded graph and typed-record admission, exact ELF and sidecar bindings,
checker-defined machine obligations, and validated source-map links. For the
compact representations, decoding yields the same graph and per-site
obligations, and the checker runs the same obligations under `P`. The
trusted base for that result consists of the checker and its decoder and hash
implementations, the specified target machine, and the policy and external
identities supplied by the verifier. The checker treats compiler evidence as
input. The checker result currently makes no claim of arbitrary source-to-ELF
equivalence or chain execution. For ordinary output, a consumer trusts the
selected compiler, source closure and build configuration for interface
semantics, as well as CKB consensus execution for transaction acceptance.

Authorization is separate. An independently verified artifact still requires
the correct live deployment, full Script identity, input and output groups,
and chain context. A digest establishes identity relative to a trusted
reference. It cannot authenticate an arbitrary producer's metadata on its
own.

## Reproduced admission failure

The recovered unsplit range-swap/funding loop emitted a 217,720-byte ELF with
SHA-256 `df13b9862036a1d6a0f42a892b198d26953947aba9d7bb83f315327d40b44389`.
The original 4,918,820-byte lowering record has SHA-256
`fc845554990773eb8e3302e8b95ee14b5b0884aa8074f0d5af571f25c4bce6ad`.
`cellc verify-artifact` reproduced V2400 at 4,194,304 bytes. The earlier
169,888-byte ELF in the [roadmap report](DEFI_ROADMAP_IMPLEMENTATION.md) is a
different combined range and custody specimen.

| Unsplit loop section | Bytes | Shape |
| --- | ---: | --- |
| Machine blocks | 2,338,162 | 4,778 blocks |
| Bound typed semantics | 1,306,872 | Entry bodies, layouts and foundation |
| Entries | 774,899 | 73 entries, including 623,610 bytes of fixed-result call records |
| Edges | 421,253 | 7,059 edges |
| Proof records | 17,295 | 88 records |

The historical inlined source emitted a 4,503,252-byte record with 4,723 blocks
and 6,984 edges. The retained shared-loop prototype has 55 additional blocks
and 75 edges. Fixed-result call records account for much of the added byte
cost. The two specimens come from successive experiments with different
source shapes. They establish evidence attribution within each snapshot,
while a compiler pass experiment on the same source is needed to isolate
inlining effects.

## Architecture candidates on the recovered records

These experiments substitute representations holding the ELF constant.
Values in the estimates for machine reconstruction and staged function
bodies count the residual wire only. A production decoder or proof kernel
would still have to discharge the original obligations.

| Representation or analysis | Inlined verifier bytes | Unified loop bytes | Main engineering cost |
| --- | ---: | ---: | --- |
| Existing JSON | 4,503,252 | 4,918,820 | Repeated object keys and frame inventories |
| Common per-entry result frame | 4,270,349 | 4,329,218 | Check frame ownership once and bind all call sites |
| Numbered edge table alone | 4,181,391 | 4,593,426 | Closed and canonical edge code table |
| Shared result frame and numbered edge table | 3,948,412 | 4,003,748 | Reversible normalization and an extra wire-form check |
| Shared result frame and sparse block columns | 3,901,955 | 3,956,534 | Define when empty fields are meaningful and preserve exact canonical legacy binding |
| Binary encoder prototype | 2,020,815 | 2,154,133 | Schema-specific canonical bounded decoding, reproducible tooling and consumer migration |
| Machine reconstruction size estimate | 3,623,723 | 4,029,314 | Reconstruct exact graph conventions, re-prove coverage and constrain analysis cost |
| Staged function-body size estimate | 3,871,056 | 4,267,039 | Verify and bind summaries and imports, bound total work and authenticate the retained bodies |

The binary prototype interns sorted field keys, writes minimal variable-length
integers and uses 32 raw bytes for hex digests. Its five-run median in the
research encoder was 0.135 seconds for the loop specimen. That is an encoding
experiment only. A production format needs canonical decoding, input and
expanded-work bounds, and bidirectional mutation tests. The deterministic
encoding requirements in CBOR are a useful baseline for those rules.
[RFC 8949](https://www.rfc-editor.org/rfc/rfc8949.html#section-4.2.1)

A content-addressed graph can deduplicate equal layouts and immutable
semantic subgraphs. Sharing across compilation units also requires checking
references under the correct domain, rejecting cycles and verifying producer
and consumer context. Function-level proofs must constrain the exact body,
call ABI, effects, aliases, failure and resource obligations. Claimed summary
hashes do not replace proof checking. Use locally validated frame reuse now
and reserve semantic summary reuse for a checker able to verify those
interfaces compositionally. Proof-carrying code supplies the framework for
untrusted supplied facts under a trusted policy. Bounded translation
validation supplies another model for matching compiler stages, with
explicitly limited loop coverage. [Necula](https://doi.org/10.1145/263699.263712) · [Alive2](https://doi.org/10.1145/3453483.3454030)

The implemented lane combines the shared result frame with reversible indexed
edges. Exact wire hashes remain distinct. CFG membership uses binary search
over the verified sorted ranges and edge table in place of linear scanning
for each decoded flow. This is independent of encoding. The recovered loop
ELF and earlier inlined ELF both pass advanced verification with this
representation. The loop saves 915,072 bytes and leaves 190,556 bytes of
headroom under the same cap.

A separate decoder experiment read RISC-V instructions directly from the
loaded ELF and reused the record's block boundaries. It recovered all 7,059
endpoint pairs for the unified loop once same-block loops and relaxed branches
were recognized, and recovered all endpoint pairs for both split controls.
It still disagreed on the edge kind for 170 unified-loop edges, 128 swap
edges and 119 funding edges. A relaxed two-instruction branch and other
conditional sequences can give the same local instruction shape. This
experiment does not establish that the compiler's graph classifications or
typed labels can be elided.

| Archived comparison specimen | ELF bytes | Baseline record bytes | Compact record bytes | Largest checked entry frame |
| --- | ---: | ---: | ---: | ---: |
| Unified loop | 217,720 | 4,918,820 | 4,003,748 | 20,528 B |
| Split swap check | 152,744 | 3,608,663 | 3,425,933 | 13,392 B |
| Split funding check | 101,824 | 2,325,681 | 2,212,905 | 9,664 B |

The repack experiment reuses the exact ELF in each row, including machine
stack allocation and ABI. The table measures individual entry frames from the
checked lowering declarations. The pinned node does not expose the stack
high-water mark across nested calls. The roadmap records signed
[split settlement](DEFI_ROADMAP_IMPLEMENTATION.md#quotes-for-swaps-and-position-funding-in-one-pool).
The algebraic identity of the repacked executable keeps its execution
semantics for identical inputs. A signed unified settlement is a separate
test and requires matching its original transaction and deployment inputs.

The ordinary and advanced split controls each committed all 44 signed
transactions on the pinned private CKB node. All seven protocol ELFs, all 44
raw transaction hashes and all 44 signed serialization hashes matched. Cycles,
transaction lengths and witness lengths matched for every case. The two-wallet
settlement took 6,955,007 cycles, 7,208 transaction bytes and 3,745 witness
bytes in each path. The ordinary run emitted zero lowering records. The
advanced run emitted seven. The ordinary report SHA-256 is
`cbd6a3da5bb561ba415891bf697fd01b3219fafd26d4f69b10475834400a16a2`.
The advanced report SHA-256 is
`b7bde9370da7c169d03ed3768d1d9a6a05c14ad81ac7737b1af4a52417a267af`.
The two-wallet case's combined artifact admission, materialization and live
resolution measured 2.002 seconds in the ordinary path and 37.180 in the
advanced path. Each is one observation that includes local RPCs. The node
does not expose observed VM stack high-water marks or peak VM memory.

The standalone checker admitted the reconstructed unified package in
41.087 seconds at 175,200 KiB peak RSS in the debug build. The pre-change
wire was rejected at preflight in 0.088 seconds, which is an admission
baseline rather than a performance baseline for successful verification.
Matched successful checks with the same checker measured 24.224 versus
24.621 seconds on the original and compact split swap artifacts, and 7.632
versus 7.656 seconds for the funding artifacts. Peak RSS moved from 121,944
to 119,456 KiB and from 71,480 to 69,440 KiB respectively. The representation
change solves admission size in these samples. It does not establish a
verification latency improvement.

## Ordinary versus independently checked compilation

A frozen offline build of the recovered unified source under Rust 1.97.1
emits the 217,720-byte historical ELF with either assurance setting. A
matched debug CLI run after consolidating output checks and indexing fixed
result call targets recorded the following results. The command was
`cellc build --frozen --offline --artifact-assurance <mode> --json` in
separate local package copies.

| Unified build product | Ordinary | Independent |
| --- | ---: | ---: |
| Wall time | 21.495 s | 183.118 s |
| Process peak RSS | 166,616 KiB | 237,196 KiB |
| ELF | 217,720 B | 217,720 B |
| Metadata | 3,914,905 B | 3,915,479 B |
| Lowering record | 0 B | 4,012,425 B |
| Source map | 0 B | 452,450 B |

The frozen command's advanced record remains under 4 MiB. Its build context
differs from the 4,003,748-byte archived specimen. The original matched
debug timings were 19.240 and 190.024 seconds. These are individual
observations and the timed interval includes output writing.

All 15 executable packages under `examples/finance` produced ELF output
through the ordinary frozen build. The 7 library packages passed the locked
package check. A separate local packaging run built and passed
`cellc package verify` for all 22 with ordinary artifacts.
`cellc build --locked --offline` recorded their build identities in each
copied lockfile. The frozen run and the packaging run emitted zero lowering
records. The CLI
differential fixture checks the exact successful and failing CKB-VM outcomes,
entry ABI, runtime costs and generated SDK manifest for both build modes. It
also rejects a request for independent verification after an ordinary rebuild
when stale advanced sidecar files exist at the same paths.

The ordinary public SDK `complete` fixture also passed on the pinned node
with ten protocol ELFs and 68 observations across complete pool, LP, order,
allocation and route flows. Fifty-seven cases have a direct commit status.
The native settlement fixture passed nine signed commits and its intended
rejection. Its report SHA-256 is
`2cf74e8602ea2aa7c48ede105c863238cbdce268d35aab118ed77fb12e537eb5`.
The complete fixture report SHA-256 is
`111e62361c0f2c99cd7f30ae0b4ebc075cf26e6d75952091119e724e8e306c74`.

Package `build`, `build-plan`, `test` and direct file compilation default to
ordinary artifacts.
`--artifact-assurance independent` selects evidence generation and structural
checking. Rust callers select the same product with
`CompileOptions.artifact_assurance`. The existing Rust default keeps its
historical independent result. The
`--production` and `--source-contracts` build presets keep their historical
independent default. Verification policies enforce their own evidence floors.

Ordinary ProtocolBundle admits a local frozen build with separate versioned
report and bundle schemas. The CLI rebuilds from locked sources. A native
caller can reuse the immutable result of `compile_ordinary_module`. Admission
binds the actual artifact, its entry and metadata, the network and the source
closure. The SDK materializer requires the expected bundle hash from that
trusted admission before reconstructing the transaction and resolving live
code dependencies. The ordinary path supports direct Lock or Type groups
with immutable data-hash deployments. Exact and open cross-Script selection,
closed roles, explicit spawned participants and Type-hash deployment lines
retain their independent admission requirements. The Registry source-package
worker rebuilds ordinary output and reports `compiled`. Artifact policies
that require structural checks still require the independent result.

## Migration inventory

| Owner | Mandatory contract | Independent or separately selected check |
| --- | --- | --- |
| Native compiler and CLI | Source admission, type safety, ownership and lifecycle checks, checked runtime operations, deterministic ELF, metadata and witness ABI | `--artifact-assurance independent` selects machine evidence collection, sidecar hashing and independent checking |
| Cache and build plan | Exact source, target, compiler, lock graph and admission-mode keys | Separate cache entries and complete validation for advanced sidecars |
| Package graph and upgrades | Lock-authoritative package and interface compatibility with independent package/chain identity | Frozen interfaces and code-origin receipts whose policy relies on a checker report |
| ProtocolBundle and SDK | Selected compiled entry, Script group, exact CellDep, ABI, live observations and signed bytes | Verified exact and compatible-open handles where configured, and participation claims backed by their own verified evidence |
| Registry and deploy tooling | Canonical artifact and source origin, authenticated publication, declared policy and concrete deployment observations | Independent checks and certification under a policy selecting them, with a separate machine-readable assurance state |
| LSP and WASM | Source admission and bounded metadata projections | Native-only machine verification product |
| CI and release | Differential ordinary and advanced builds for representative code, exact signed VM and pinned-chain agreement | Scenario gates explicitly request advanced coverage. Publication policies retain their existing strict checker requirements. |

Tracking issues cover [record scalability](https://github.com/CellScript-Labs/CellScript/issues/119),
[build and API separation](https://github.com/CellScript-Labs/CellScript/issues/138),
[ordinary protocol composition](https://github.com/CellScript-Labs/CellScript/issues/139)
and [registry and deployment policy](https://github.com/CellScript-Labs/CellScript/issues/140).

The NovaSeal release consumer requires independently checked entry-frame
evidence. The release script explicitly requests it and compares the
resulting ELF with the upstream preflight output. At NovaSeal's tracked
`611b104f3b9a5749e6247c6c6cd2f79ecb265a4c` pin, the archived DeFi compiler and
this candidate both reject the parent Lock at `runtime:__ckb_pipe` with
V2420. The ordinary build succeeds. The nested lifetime checker needs a
bounded IPC memory-effects rule before the advanced release run can pass.
[Checker issue #141](https://github.com/CellScript-Labs/CellScript/issues/141)
