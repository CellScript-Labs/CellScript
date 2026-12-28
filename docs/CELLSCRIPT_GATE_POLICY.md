# CellScript Gate Policy

The default native CLI includes `profile-vm`. The measured review tests
in [the CLI suite](../tests/cli/abstraction_review.rs) exercise generated,
explicit and numeric sweeps, real rejection costs, identity checks and
measured control deltas. The [machine differential](../tests/abstraction_review.rs)
checks the selected and original operations against independent host
values, including rollover and rejection. Run the CLI suite serially.
Keep measurement optional for native clients and outside the browser
dependency graph. Existing measured ceilings and separate backend and
CI checks still apply. See [local measurement](CELLSCRIPT_ABSTRACTION_REVIEW.md#measure-one-entry).

For the [native abstraction review](CELLSCRIPT_ABSTRACTION_REVIEW.md),
`backend` and `ci` invalidate the five sample files and the decision report
under `target/cellscript-cost/abstractions-<mode>/` before the full compiler
suite. The owning tests emit 136 independently checked local samples.
After the suite, `check-cost-evidence` checks the existing cost and multi-Script
reports, then checks the companion directory supplied with `--abstractions`.
It writes `decisions.json` only after successful reconciliation. Frozen limits
and the v3 wire format remain in force. Keep the CLI suite serial, including
the cold and warm cache tests. Missing evidence cannot pass as an estimate.

The [signed partial fill](../examples/ckb-sdk-builder/README.md#partial-fill-review)
and [translation comparison](../tests/translation_replay.rs) require their
own external inputs. A local sample never substitutes for either check.
No node, solver or new runtime is required for ordinary compilation.


For [packed transaction transcripts](CELLSCRIPT_SIGNING_TRANSCRIPT.md), run
`cargo test --locked -p cellscript --test structured_vectors --test artifact_checker personalized`
and `cargo test --locked -p cellscript --test cli personalized -- --test-threads=1`
with Node 22. These tests check digest parity, machine admission and
[ordered VM observations](CELLSCRIPT_SIGNING_TRANSCRIPT.md#checking-which-signing-operations-ran)
across branches and bounded loops. Require identical stepped and ordinary
group exits and cycles. Keep the observer's memory reads out of resource
comparisons.
Signing authority and node execution require independent evidence.

For [resolved Lock writers](CELLSCRIPT_SIGNING_TRANSCRIPT.md#resolved-lock-writers),
run `cargo test --locked -p cellscript-ckb-adapter -p cellscript-artifact-checker`.
Check the full ordered coverage, selected Lock group, message and descriptor
before and after seal edits. Include a dependency on a resized extra, a
disjoint parallel pair, stale input observations and a restored response
with altered coverage. Require both SDK modes to reproduce the same final
bytes in downstream trials. Check the actual verifier separately.

For [segment extensions](CELLSCRIPT_SIGNING_TRANSCRIPT.md#appending-a-signed-segment),
also run `cargo test --locked -p cellscript --test cli cellc_generated_builder_resolves_external_lock_messages -- --test-threads=1`
with Node 22. Compare both reviews to the independent checker. Changing an
omitted prior output or seal must reject the append even if the digest
matches. Require separate signature and execution checks for raw layouts.

For [CPC wallet signing](CELLSCRIPT_SIGNING_TRANSCRIPT.md#collecting-cpc-proofs-in-a-generated-wallet),
run `cargo test --locked -p cellscript --test cli cellc_generated_builder_checks_unanimous_cpc_transitions -- --test-threads=1`
with Node 22 and the website TypeScript dependency installed. Exercise both
assurance modes, partial responses, changed frames and the final wallet
digest. The CLI fixture uses a test double. Check actual signatures in
the independent protocol harness and compare all signed bytes to the
committed transaction.

For [reservation changes](CELLSCRIPT_SIGNING_TRANSCRIPT.md#resizing-cpc-approval-reservations),
the same test checks equal-size repartitioning, moved seals, stale reviews,
wrong selectors and explicit refusal. Compare the complete packed candidate
hashes to the Rust extension plan in both assurance modes before dispatch.

For [CPC execution review](CELLSCRIPT_SIGNING_TRANSCRIPT.md#reviewing-cpc-execution-before-dispatch),
run `cargo test --locked -p cellscript-ckb-adapter`. Require the same
typed message contract across all candidate sites. In downstream trials
compare the selected caller to a fresh VM observation on both probe and
signed bytes. Include a wrong caller with the same digest and a complete
report supplied without a trace.

For [shared Lock and Type status entries](CELLSCRIPT_PROTOCOL_BUNDLE.md#one-status-entry-for-lock-and-type-groups),
run `cargo test --locked -p cellscript --lib --test policy_artifact_checker lock_and_type`.
The focused tests compare machine bytes, execute both roles, exercise editor
diagnostics and reject inconsistent entry contracts after sidecar rebinding.
Role admission and authorization correctness require separate evidence.

Default native builds retain the bounded declaration/owner evidence needed for
nominal aliases and interface handles even without `--source-contracts`. Optional export cannot bypass
required independent type admission. The flag still requests complete source
contracts and constant-value evidence; see the
[public interface boundary](CELLSCRIPT_PUBLIC_INTERFACES.md).

`interface-diff --checked --old old.elf --new new.elf` compares only independently
verified complete bundle projections. It requires source-contract evidence and
canonical neighboring sidecars; declaration-only JSON is insufficient. Qualified
nominal owners resolve aliases, while distinct same-width owners remain distinct.
This is an offline contract check, not deployment or source-equivalence evidence.

`require_maturity`, `require_time`, `require_epoch_after` and
`require_epoch_relative` remain deferred: production policy rejects them, and
development artifacts abort with runtime error 86. The `occupied_capacity`
floor is likewise deferred (error 87). These helpers do not establish CKB since
constraints or capacity bounds. Bare named `spawn` is rejected with source error
E1021 in development, production and metadata-only analysis. It has no runtime
helper or deferred feature. Resolved user functions named `spawn` and
manifest-bound CellDep spawn APIs retain
their separate transport contracts. IPC `pipe_read` returns a complete eight-byte
scalar or aborts with error 1; `inherited_fd` admits indices below both the
reported count and its 64-entry copied prefix, otherwise aborting with error 1.

The [unified compilation strategy](CELLSCRIPT_COMPILATION_POLICY.md) removes
user-facing optimization levels. Current differential tests compare the normal
strategy with internal diagnostic builds. Earlier O0/O3 descriptions below
record the historical implementation and frozen measurements. They do not
expose supported level selectors in the current compiler.

CLI/iCKB integration tests retain serial execution and immutable checked-in
fixtures. The iCKB production gate validates the historical claim and its
matrix. Current executions must match a separate, twice-measured 0.40
regression matrix with no production claim.
See the [test resource boundary](CELLSCRIPT_TEST_RESOURCE_BOUNDARY.md)
for private bundled-example copies, behavior-file ownership and the explicit
unapproved iCKB candidate exporter. File splitting does not relax gate thread
counts or production-equivalence requirements.

The `ci` and `backend` gates run the compiler's tests with 32 MiB test threads
(`RUST_MIN_STACK`). Debug frames are several times the size of release frames,
and a test that compiles a bundled example in process needs more than the
2 MiB a test thread gets by default. A `RUST_MIN_STACK` set outside the gate
is kept.

The CKB acceptance build selects `--entry-lock lock_id_commitment` for the
Timelock deployment. Its borrowed fixed-size hash requires a verified caller
context. The production validator requires the same ELF hash for the bundled
deployment build and the independently scoped Lock. The harness still builds
every Action and Lock separately with strict checks.

For a fully checked successor of one consumed resource, PP0150 can recognize
a cumulative field advancing to a preserved upper limit under a strict guard.
It can also recognize adding the guarded difference between a prorated value
and the prior field. Both time bounds must dominate the elapsed and period
calculations. The limit and both endpoints must come from the consumed Cell
and be preserved on the successor. This evidence covers the field bound only.
Exact multiplication, payment to a recipient and balances across Cells need
independent checks.

## 0.40.0-beta.1 prerelease publication — 2026-12-26

The maintainer authorized a manual GitHub prerelease for this beta after
local validation, with the full gate result and pending evidence disclosed.
The [beta notes](releases/CELLSCRIPT_0_40_BETA_1_RELEASE_NOTES.md) list the
open items. This decision leaves the acceptance ledger, gate checks and
stable release criteria unchanged and applies only to this tag.

## 0.40.0-alpha.1 preview publication — 2026-12-20

The maintainer authorized this preview after local tests, the website build
and commit checks. The release gate stopped at the 0.40 capability ledger.
The [release notes](releases/CELLSCRIPT_0_40_ALPHA_1_RELEASE_NOTES.md) and
attached validation archive record the open checks. The standard CI and
release workflows remain enabled. Manual publication applies only to this
preview. No later tag inherits this exception.

## One-version alpha publication exception — 2026-10-28

The maintainer authorized `v0.33.0-alpha.1` publication after compiler integration
testing, without CI or peripheral review. This does not count as a successful
backend/dev/ci/release gate or stable admission. The exact alpha tag is excluded
from automatic CI/release workflows; later tags retain the normal gates.
The [alpha release notes](releases/CELLSCRIPT_0_33_ALPHA_1_RELEASE_NOTES.md) and
[test receipt](reports/bounded-runtime-v129-alpha-tests.json) record what ran.
Ordinary commit checks still apply to the packaging change.

The [bounded-runtime admission candidate](CELLSCRIPT_BOUNDED_RUNTIME_ADMISSION.md)
retires the four blanket proof flags for the existing checked profile. Final
backend/dev/ci evidence must identify one unchanged candidate revision. Earlier
focused-check descriptions below document incremental coverage; statements that
a blanket flag remains mandatory describe those earlier implementation steps.

`cellc explain collections [INPUT] [--json]` is experimental native declaration
and resolved-storage analysis for Edition 2027 collections. It compares maximum one-time
reservations with incremental growth from empty owners, includes resolved unused
record/generic declarations, and reports shared byte/event shortfalls without
changing compilation or allocation policy. `fits` describes those scenarios;
it is not program-path, worst-case, stack-peak or production admission evidence.
Focused checks are `cargo test --locked -p cellscript --test cli
cellc_explain_collections -- --test-threads=1` and the
`budget_scenarios_include_alignment_records_retired_buffers_and_shared_limits`
library test. CLI changes also need the ordinary commit/integration gates at
their respective checkpoints. The JSON report is separate from compile metadata
and does not add data to the browser payload. Report v2 retains those scenarios
under `owners` and adds `storage.values` and `storage.schema_fields`. These show
actual backing, resolved element width and applicable capacity or codec/selection
bounds, without inferring storage from a type name alone. Fixed local vectors
retain their 256-byte backing regardless of `with_capacity`'s argument.

Collection hover uses the same declaration cost model as the CLI. Run
`cargo test --locked -p cellscript --lib collection_budget_hover`,
`cargo test --locked -p cellscript --test selection_bundle editor_cross_package_budget`
and `cargo test --locked -p cellscript-wasm --features wasm,language-service --lib wasm_collection_budget_hover`
for local/virtual documents, imported generic layouts, unsaved dependency changes,
unavailable invalid layouts and optional browser language-service parity.
Keep the existing CLI and budget model tests when changing the shared calculation;
these hints do not change allocation behavior or the default browser metadata.

Storage projection changes also require `cargo test --locked -p cellscript --lib
collection_explanation`, `cargo test --locked -p cellscript --lib
collection_storage_hover` and `cargo test --locked -p cellscript --test
structured_vectors stack_with_capacity_requests_keep_the_same_actual_fixed_capacity`.
Run both `cargo test --locked -p cellscript-wasm --features wasm` and
`cargo test --locked -p cellscript-wasm --features wasm,language-service` to check
the default payload boundary and optional shared hover. The pure
`collection-explanation` feature is enabled by native CLI/LSP and forwarded by
the optional browser language service; it requires no native protocol runtime.
IR source-binding hints are observational and do not change executable
instructions, serialized compile metadata or hash authority.

`cargo test --locked -p cellscript --test collection_budgets` compares the CLI
report with an independent arena model and source execution at exact byte/event
budgets, one alignment unit short and one allocation event short. These finite
profiles include interleaved Vec/Map/Set operations and O0/O3; their explicit
100-million-cycle execution limit is a measurement allowance, not a frozen
business resource ceiling.
`cargo test --locked -p cellscript --test selection_bundle allocated_transfer_preallocation_policy`
compares actual-count and full-maximum reservations in the complete transfer
program. It writes `target/collection-preallocation-comparison.json`, including
candidate exceedances of the existing frozen limits. Baseline observations must
still match exactly; a passing experiment does not admit the candidate policy.

`cargo test --locked -p cellscript --test selection_bundle cross_package`
checks readonly helper extraction into locked dependency packages: complete
settlement and byte/record migration through the checker, SDK/adapter and all
required VM groups, plus copied generic records after a local owner is dropped.
Bounds and source/schema substitutions must reject; package variants retain the
original numeric resource ceilings. Run the complete `selection_bundle` suite
when changing these shared fixture paths. This does not export module-local
catalog/shape/owner declarations or establish complete source equivalence.
With the `lsp` feature, the same suite's `editor_cross_package` case checks
imported/aliased schemas, nested-record payloads, same-name decoys, private
visibility and unsaved dependency edits, including unfinished trailing-dot
completion with unchanged document diagnostics. Changes to field resolution or workspace
buffer overlays also require `cargo test --locked -p cellscript --lib lsp::`.

Experimental #47 arena, allocated vector and ordered Map/Set primitives use
`cargo test --locked -p cellscript --lib value_arena -- --nocapture` for VM/model
comparison, memory guards, exhaustion and ordering. Source runtime coverage uses
`cargo test --locked -p cellscript --test allocated_runtime`; structured contract
and mandatory blocker mutations use
`cargo test --locked -p cellscript --test artifact_checker allocated_values`.
Collection input/result transport uses
`cargo test --locked -p cellscript --test artifact_checker allocated_transport`.
Scalar definitions in collection bodies additionally use
`cargo test --locked -p cellscript --test artifact_checker scalar_definitions_`
and `cargo test --locked -p cellscript --test artifact_checker scalar_comparisons_`
for typed operand/result bindings, arithmetic guards, mandatory inventories and
materialized/fused comparisons with rebound branch predicates and targets.
Whole-definition bypass mutations must reject even with intact definition
bytes and rebound control-flow metadata; the fixture also checks that the
mutation changes actual VM execution. Both fused successors remain visible to
the successful-path coverage check. A successful EXIT disguised by a returning
syscall annotation must fail this coverage check independently of lifetime checks.
Cell-coordinate, selection and nested-view bodies use the same scalar contract;
`cargo test --locked -p cellscript --test artifact_checker bounded_scalars::`
covers arena-free helpers, full settlement/migration inventory, changed arithmetic
and bypasses that change VM execution. Checked nested bodies may compose only
after instruction/lifetime validation and cannot hide required definitions.
`cargo test --locked -p cellscript --test artifact_checker bounded_parameters::`
checks six scalar entry/argument types after expanded coordinate, fixed-value
and nested-view arguments, including stack words and erased call evidence.
`cargo test --locked -p cellscript --test artifact_checker bounded_calls::`
checks forwarding, substituted sources, skipped preparation and clobbers after
preparation. These extend collection-helper transport without claiming complete
upstream value provenance.
`cargo test --locked -p cellscript --test artifact_checker bounded_properties::`
checks typed Input/Output scalar property runtime bodies and call sites at
O0/O3 with transaction/group sources. Zeroed runtime results must change actual
VM behavior and reject after rebinding; wrong coordinates/results, ignored
statuses, erased property evidence and overwritten live coordinates also reject.
Immediate coordinate-to-property reads retain optimized forwarding. Run `cell_data_views` and
the complete selection-bundle suite for shared property/source behavior.
`cargo test --locked -p cellscript --test artifact_checker bounded_hash_properties::`
adds full-hash source substitution, coherent result-buffer aliasing, intervening
helper writes and large-frame addressing at O0/O3. Changes to these retained
buffers also require the complete checker and Cell/nested/selection suites.
`cargo test --locked -p cellscript --test artifact_checker bounded_results::`
checks six scalar result types across collection/Cell/nested helper calls,
including calls without scalar parameters and with outgoing stack arguments.
Rebound mutations zero or redirect received values and change stack restoration;
the oracle checks changed VM outcomes for zeroed results. Result reception does
not by itself establish the callee's value computation or later preservation.
`cargo test --locked -p cellscript --test artifact_checker allocated_isolation::`
checks writes between collection operations: ordinary helper results cannot be
redirected into arena headers, records, elements or descriptors, and finite
tuple-copy loops cannot overwrite an arena or use invalid counts/strides.
`cargo test --locked -p cellscript --test allocated_runtime --test owned_collections`
retains legacy stack Vec and tuple behavior alongside local allocated owners.
`cargo test --locked -p cellscript --test allocated_runtime scalars::` compares
O0/O3 results with independent integer/boolean models, including signed extrema,
width boundaries and invalid divisors/shifts. These definition checks do not
establish parameter/aggregate provenance or preservation across arbitrary writes.
Transport wide-result cases include small/large arenas, short/maximum byte arrays,
`u128`, records and complete-transfer Map slices. Rebound copies/publications
must reject altered bytes, widths, destinations, erased evidence and overlapping
private storage. Changes to this shared path require the full checker suites,
`allocated_runtime`, `owned_collections` and `selection_bundle`; existing business
resource ceilings remain unchanged. The allocation admission blocker stays in place.
`cargo test --locked -p cellscript --test artifact_checker allocated_copy_lifetime::`
checks retained collection-copy buffers and pointer slots against intervening
helper writes at O0/O3, with VM-changing rebound mutations and mutable-record,
snapshot and owner-drop positives. The same full-suite requirements apply.
These rebound cases include typed owner availability across moves/drops,
branch joins and loop backedges, nested lexical loans and helper argument
evaluation. ABI-compatible reference temporaries retain read-only authority.
Run the complete checker suite when changing this shared typed-CFG analysis,
and the `owned_collections` / `allocated_runtime` suites for accepted source
programs. This does not replace allocation machine-state/source proof.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_initializers`
for constructor machine binding: all state/descriptor stores, large offsets,
multiple owners, erased markers and a bypass with the machine CFG rebound.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_allocations`
for rebound allocation budget predicates, state/record writes, zeroing and site
inventory mutations at small/large arena bounds. Run `allocated_runtime` and
`selection_bundle` for accepted operations and unchanged frozen resources.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_lifecycle`
for record walks, resize scratch/copy/retirement, explicit release and parent/child
allocation boundaries, including large second-owner offsets and rebound CFG
bypasses. Primitive VM/model coverage remains `--lib value_arena` above.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_descriptors`
for reserve/drop admission and publication, member widths/limits, missing ranges,
child-entry bypasses and large private frames with temporary spill budgets.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_elements`
for copied-record byte loops, insert/remove overlap direction, clear/length
updates, missing element ranges and reserve-child bypasses at large offsets.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_ordered`
for owned binary-search bounds, integer/byte key ordering, found/index results,
update-child branch selection and rebound entry bypasses, with all admitted key
profiles and local/read-only helper aliases retained as accepted programs.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_reads`
for owned indexed copies, pop/remove ordering, conditional Map results and
missing-key failures. Run `cargo test --locked -p cellscript --test artifact_checker allocated_sorted_bodies`
for typed batch counts, empty destinations, overlap/overflow checks, numeric/byte
ordering, distinct-key reservation and last-value copying, including empty and
singleton input, large second-owner offsets and rebound child-entry bypasses.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_helper_parameters`
for readonly helper pointer/extent ABI spills, register/stack boundaries,
forwarding signatures, mixed nested/coordinate decoder prefixes and full/partial
body overwrites. Run the complete checker suite after changing the shared
prologue or memory-effect analysis. This checks callee spills and preservation;
caller pointer provenance and borrowed read bodies are checked separately below.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_scalar_parameters_`
for scalar entry spills alongside readonly collection handles, mixed-width ABI
arguments, register/stack transitions and a VM-observed corruption. Caller scalar
provenance and body value preservation remain separate obligations.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_scalar_calls_`
for caller scalar preparations, exact evaluated-source substitutions, omitted
markers, CFG bypasses and argument preservation to the consuming helper. Keep
the full checker suite for changes to the shared path/memory-effect analysis.
Run `cargo test --locked -p cellscript --test artifact_checker bounded_results`
for scalar-only wrapper layout, repeated reads, typed result destinations and
outgoing-stack restoration, plus callee scalar return sources, mandatory return
inventories and result preservation through shared epilogues.
Keep the cached-read helper/CFG regressions and
frozen business resource checks when changing caller slot allocation.
Run `cargo test --locked -p cellscript --test artifact_checker collection_queries_`
for owned/borrowed descriptor queries, ordered membership results and rebound
scalar publication mutations. Changes to shared query recognition also require
the collection runtime, complete checker and frozen selection/transfer suites.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_paths`
for rebound whole-operation bypasses, including partial/all owner retirement
and borrowed query publication, plus non-fused branch predicates, condition
sources, successor targets and mandatory branch inventories at O0/O3.
Changes to this shared successful-path check
require complete checker, collection runtime and selection/transaction suites;
scalar and Cell/nested operation coverage must continue to compose.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_helper_calls`
for constructor/parameter pointer origins, same-type owner substitution, exact
owned extents, paired forwarded lengths and full/partial retained-binding writes.
Cases cover lexical reborrows, both predecessors of a branch join, pointer
clobbers between loop iterations, register/stack boundaries, O0/O3 and large
arenas. Large record and ordered-collection cases
must remain within the existing checker state/fact/step budgets.
Run the full checker and existing collection/selection suites after changes to
this shared CFG provenance analysis. These checks do not replace complete
machine retirement, complete input/result provenance or source correspondence.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_borrowed_reads`
for readonly extent/descriptor/record-walk checks, searches, indexed copies,
conditional and required Map reads, erased inventories and partial-entry bypasses.
Run `cargo test --locked -p cellscript --test allocated_runtime allocated_borrowed_reads`
for copied records, valid/missing keys and boundary/overflow indexes at O0/O3,
512/65536-byte arenas and register/stack ABI boundaries. These reuse the owned
descriptor and read recognizers; run the full checker and collection/selection
regressions after changes. Key/index staging, final source result values and
whole-operation lifecycle/correspondence remain pending.
Run `cargo test --locked -p cellscript --test artifact_checker allocated_coordinate_calls`
for exact guarded-write spill/restore composition before coordinate-bearing calls,
and `cargo test --locked -p cellscript --test allocated_runtime allocated_coordinate_helpers`
for the same register/stack, forwarding and large-arena programs in CKB-VM.
The mixed arena/nested/coordinate prefix fixture also includes a caller mutation.
Changes to the shared guard recognizer require the full checker suite and existing
collection/selection regressions; successful guard composition does not replace
the separate arena provenance check or admit general outgoing-frame control flow.
Complete input/result provenance, value transport and whole-operation source correspondence remain separate;
the allocation admission blocker remains mandatory.
Run the complete checker and `selection_bundle` suites when changing the shared
typed-block flow check; frozen resource ceilings must not be raised incidentally.
Sorted-batch cases cover order checks, duplicate policy, empty/pre-reserved targets,
array literals, small integer context, unchanged input and cost comparison.
These do not replace backend/CI, independent allocation/ownership admission or
complete aggregation/deduplication acceptance. See the
[experimental memory contract](CELLSCRIPT_BOUNDED_RUNTIME_FOUNDATIONS.md#experimental-allocator-and-vector-machine-primitives).

The `named_collections` compiler/LSP/doc tests, `named_runtime_snippets` and
`wasm_named_collections` cover declarations and the explicit proof boundary.
`cargo test --locked -p cellscript --test owned_collections` checks local owner
moves, copied reads, iteration and non-escaping read-only helpers, including
mutation/drop during argument evaluation and separation from Cell lifecycle
authority. Syntax seeds accept local construction and deduplication with the
allocation proof blocker; aggregation with read-only helpers also compiles.
The `allocated_runtime` suite covers separate caller/callee storage, helper
forwarding, early returns, stack arguments and witness-driven aggregation and
deduplication against host oracles. `value_return_abi` checks fixed struct,
1–64 byte-array, Hash and Address returns. Arrays of 1–8 bytes retain the scalar
ABI; wider byte results use caller-owned buffers. Matching checker mutations
must reject removed buffer copies and rebound width/layout changes.
The `selection_bundle allocated_multi_asset` fixture composes allocated Map/Set
operations with retained Cell reads, native/generated manifests, canonical
transaction serialization and all-group VM execution. Its equivalent fixed-array
program runs the same 44 cases at O0/O3 with identical packed transaction bytes.
The separate `collection_transfer_resources.json` freezes 24 O3 observations,
source/ELF/transaction identities and numeric ceilings; the
`frozen_transfer_resources` test checks source binding and case inventory.
Keep the existing settlement/migration resource ceilings unchanged when
refreshing the transfer fixture. Run `artifact_checker
allocated_writes` for rebound write-guard mutations, plus the full checker suite
when changing its shared memory-effect proof. The `multi_asset_transfer`
LSP/WASM checks retain the experimental admission boundary. These checks do not
replace allocation semantics proofs or final business resource acceptance.
Fixed Cell SDK changes use the `fixed_cell_builder` native/TypeScript vectors,
the existing `nested_builder` suite and the complete transfer fixture, which
executes SDK-generated Cell bytes. Generated packages must still pass their
`npm run build` TypeScript check. The flat encoder enforces source field widths
and canonical booleans; it does not certify the metadata or business invariants.
For ordinary fixed records, the [Batch SDK comparison](reports/0.40/BATCH_WIRE.md#sdk-comparison)
checks generated TypeScript against native codecs and passes both rows to
the VM. Include it in the focused `finance_concentrated_pool` run.

Experimental exact-role builder changes use the focused `selection_bundle` and
`bounded_cell_selection` integration suites, plus adapter/CLI ProtocolBundle
regressions. They cover source-derived catalogs, canonical nested data, v2
materialization and rebound substitutions; they do not replace backend/CI or
complete business acceptance. See the [selection contract](CELLSCRIPT_BOUNDED_CELL_SELECTION.md).
The `selection_bundle mixed_settlement` case adds generated participant bindings,
exact deployment-line admission, canonical transaction bytes, local resolver
substitution checks and all-group VM execution for the complete settlement
example. Local fixture observations do not count as live-node evidence.
The `selection_bundle nested_migration` case compares complete native/generated
Document and release-note bytes with independent Molecule vectors, reuses the
entry encoder and adapter, and executes migration, Registry and Lock groups at
1/3/8 documents. It records unavailable memory metrics explicitly; the observed
cycles/bytes/capacity are recorded separately from complete acceptance.
The `selection_bundle record_migration` case compares named and explicit-bound
record programs at O0/O3, including SDK/adapter bytes and all required groups.
It covers strictly increasing record identities, the exact aggregate byte limit
and over-budget rejection. Focused `record_migration` checker/LSP and
`wasm_record_migration` tests cover paired payload substitutions and helper
authoring. They retain all proof-admission blockers and do not replace final gates.
The complete `selection_bundle` suite also checks frozen O3 business-resource
fixtures. It replays every required group through the standard scheduler, checks
exit/cycle parity, observes combined stack use and touched guest pages, and binds
source/ELF/full-transaction hashes to separate ceilings. Maximum-batch late-invalid
group cycles are recorded without inventing a failed transaction total. The suite
also covers full 32-Cell scans, their combination with maximum-batch late business
failures, and separate 33rd-input/output rejection cases. All 35 frozen cases
must retain their exact identity and resource observations; new combinations do
not authorize raising existing ceilings.
See the
[resource scope](CELLSCRIPT_BOUNDED_RUNTIME_FOUNDATIONS.md#frozen-complete-program-resource-fixtures);
finite fixture ceilings do not establish a global worst-case bound.
The `artifact_checker cell_view_helper` cases cover coordinate transport and
callee parameter-slot lifetime. Rebound body-store mutations exercise every
write width, partial overlap and register/stack parameters, with and without
`.data` projection. Changes to these shared memory effects require the complete
artifact-checker integration suite and business bundle regressions as well.
The `artifact_checker cell_view` cases also cover caller-local constructor/alias
instructions, erased producer markers, bypassed construction and full/partial
coordinate overwrites before helper calls. Retain the nested-data runtime cases
to exercise calls across normalized far branches.

The exact ZK application checks include bounded counter-set producer fixtures,
independent complete-set checker mutations and separate per-VM resource replay.
The example walkthrough checks native/CCC/generated-SDK set parity and lifecycle
manifest decisions. Controlled host cost studies and pinned-node conflict tests
remain explicit opt-in measurements. For the 2026-10-12 ZK work the maintainer
requested targeted checks only: these checks were run directly, while CI and
gate scripts were not executed. See the [counter-set contract](CELLSCRIPT_ZK_COUNTER_SET.md)
and [cost study](CELLSCRIPT_ZK_COST_STUDY.md) for evidence scope.

Native package builds can explicitly request bounded source declaration evidence
with `cellc build --target riscv64-elf --source-contracts`; the corresponding
inspection command is `cellc build-plan --source-contracts`. Default builds
retain ordinary metadata size budgets and include only catalogs required for
nominal alias or interface-handle admission. Open
module projection rejects missing evidence. The option does not establish
compatibility, source equivalence, deployment identity or runtime admission. See
the [interface receipt boundary](CELLSCRIPT_OPEN_INTERFACE_RECEIPT.md).

CellScript uses one top-level gate entry point:

```bash
./scripts/cellscript_gate.sh <commit|dev|ci|backend|release|release-quick>
```

The lower-level audit scripts remain available for focused debugging, but they
are implementation details of the gate policy. Prefer the unified gate when
deciding whether a change is ready.

## Offline ProtocolBundle role analysis

The [role analysis](CELLSCRIPT_ROLE_ANALYSIS.md) uses the ordinary independent
artifact checker. Run the focused CLI test below after changing its bounded
assignment, result or diagnostic contract. It exercises both library and CLI
admission. Signed group execution requires a separate node fixture.

```sh
cargo test --locked -p cellscript --test cli protocol_bundle_checks_three -- --test-threads=1
```

## Gate Modes

`commit` is the default when no mode is supplied. Choose checks by the decision
being made: an ordinary commit, an integration checkpoint, merge readiness, or
publication. Do not run a full integration or release gate solely because a new
commit is being created.

### Ordinary commits and pushes

`commit` checks staged and unstaged diff whitespace, native source policy,
documentation status and local Markdown links. It syntax-checks changed shell
scripts. For changed Rust sources or Cargo manifests/locks, it checks formatting
and runs locked host `cargo check --all-targets` for the nearest package manifest.
Root Cargo/lock/toolchain/config changes select all workspace packages; the WASM
package keeps its explicit `wasm` feature. This gate does not execute test suites,
build reproducible RISC-V children, start nodes, require Docker/Node.js or generate
release evidence. Native documentation/source checks still use `cellscript-tools`
and may compile that tool on first use.

Change selection is the union of staged, unstaged and non-ignored untracked paths
in the current repository. Checks inspect working-tree files; this is not an
isolated validation of the staged Git tree. Finish edits before running it, and
rerun affected checks after changing the proposed commit. Submodule contents need
their own applicable checks; a parent gitlink does not run those checks for them.

Add focused regressions for behavior changes: compiler/DSL tests for the changed
semantics, the relevant service/editor tests for their consumers, and targeted
machine/VM mutations when changing backend contracts. Documentation or archived
report cleanup needs links, checksums and relevant source-policy checks, not VM
rebuilds. No automatic path classifier establishes semantic test coverage.

Use `dev` at local integration checkpoints, `ci` before merge-readiness claims,
and `backend` before accepting backend changes as integrated. An unrelated
existing failure in a heavier gate must be reported but does not block an
ordinary commit whose applicable checks pass. Failures in the changed behavior
remain blockers for claims that it works. Publication and production acceptance
still require `release`; `release-quick` remains a heavy compile-only preflight.

### Integration and release evidence

The `dev` gate checks the native library with only `vm-runner` enabled in a
separate Cargo invocation. Workspace feature unification can otherwise hide
accidental dependencies on CLI crates. Native source-compiled ProtocolBundle
admission remains available to library consumers. The executables, REPL and
incremental session require `cli`.

NovaSeal is maintained in its own Git repository.
`scripts/novaseal_pin.json` is the tracked pin: it states the repository and
the full revision, and `./scripts/checkout_novaseal.sh` reads it to prepare a
checkout. No other file names the revision.

Every `cellscript-tools` command that hashes NovaSeal sources requires a
checkout that matches the pin before it reads anything: `check-business-corpus`
and `profile-operator-fixtures` through the resolver below, and
`check-novaseal-verifier-pinning`, the external attestation, BTC SPV and
BIP340 TCB tools, the evidence handoff and the NovaSeal devnet commands
through the release-layout `proposals/novaseal` checkout. The checkout's
`HEAD` and `origin` must equal the pin, and its tree must match the pinned
revision apart from ignored build outputs and the four generated evidence
reports under `proofs/`. A checkout at another revision, fetched from another
repository or holding local changes is refused, and the message names the pin
and the script. To move the pin, edit the pin file, prepare a checkout with
the script, run `check-business-corpus --write` and commit them together.

The `dev`, `ci` and `backend` business corpus uses a sibling `../NovaSeal`
checkout by default. Set `CELLSCRIPT_NOVASEAL_ROOT` to use a different
location. With neither checkout available, these gates fetch the pinned
sources into CellScript's ignored `target/` directory.
`./scripts/checkout_novaseal.sh ../NovaSeal` creates a persistent sibling
checkout at the same revision.

The `profile-operator-fixtures` command uses the same checkout resolver for
profile inputs and retains the recorded `proposals/novaseal/` hash paths.
Its `--evidence-root` selects the directory for runtime reports.

The NovaSeal-specific certification and release evidence tools retain their
recorded relative paths. In a disposable CellScript integration workspace, run
`./scripts/checkout_novaseal.sh proposals/novaseal` before running `release`
or `release-quick`. The release gate prepares that independent clone on
GitHub Actions, and `check_novaseal_acceptance_boundaries` requires the pin
file, the checkout script and the tools to keep verifying it.

The 0.32 dev, backend and CI paths also rebuild the pinned fixed byte-context
child twice with Rust 1.97.1 and `riscv64imac-unknown-none-elf`. Runtime tests
compare the fresh ELF with its source/lock-bound fixture and require scheduler
replay parity for the byte oracle and real parent/child acceptance scene. These
fixture ceilings are separate from the frozen general cost corpus. See the
[encoding example](../examples/bounded-byte-context/README.md) and
[child build boundary](../tests/fixtures/byte-context-child/README.md).

For 0.31.0 only, the maintainer explicitly authorized direct publication on
2026-10-01 without completing the pending review and release-evidence records.
The distribution workflow checks native source and locked dependencies against
validated candidate `6c111a30` and records the exception. It does not report a
passing full release gate or fresh public-network deployment. Other release
versions retain the normal gate. See the [0.31 release notes](releases/CELLSCRIPT_0_31_RELEASE_NOTES.md).

The 0.32 development line adds observed per-VM diagnostic replay without
changing the frozen cost oracle or ceilings. `dev`, `ci` and `backend` also
build and test the experimental exact ZK composition. The modeled-syscall
child harness remains separate from the real scheduler's parent/child and
successor-transaction tests. Those generic fixtures use a non-authorizing deterministic circuit. The
separate private-counter suite covers its real relation and scoped setup
admission, named package resolution, shared Rust/TypeScript vectors, parent
reproduction and observed stack replay; backend also runs local-node acceptance. See the
[0.32 scope](CELLSCRIPT_0_32_IMPLEMENTATION.md) and
[child boundary](../contracts/zk-transition-verifier/README.md).

`ci` also runs `examples/zk/run.sh` in a fresh ignored target directory: public
test setup, counter creation/two updates, corrupt-proof/replay rejection and
actual generated TypeScript SDK import, CCC-derived statements and proof/wallet mutation checks.
All three gates check the native counter client; the opt-in
`CELLSCRIPT_COUNTER_CCC=1` node suite exercises confirmed CCC updates with real
secp256k1 fee-input signatures. These example records do
not overwrite candidate admission evidence. The CLI suite executes a generated
schema-free SDK and its own tests to catch package-import regressions.

CI reuses the walkthrough's pinned CCC installation to independently reconstruct
the [open-handle authorization-set wire vectors](CELLSCRIPT_OPEN_HANDLE_POLICY.md).
The standalone checker's tests verify the same frozen vectors without Node.
This checks the Molecule/hash boundary, not compatible-artifact admission or
CKB runtime enforcement.

The 0.32 typed-semantics v9 prerequisite retains explicit value abilities and
checks their field support independently. Interface-inspection mutations also
check present public generic constraints after outer hashes are rebound. These
focused checks do not replace full gate validation or complete compatible-open
admission. See the [artifact boundary](CELLSCRIPT_VERIFIED_ARTIFACT_BOUNDARY.md).

| Mode | When to run | Evidence boundary |
|---|---|---|
| `commit` | Ordinary commits and pushes (default) | Staged/unstaged whitespace, native source policy, doc status and local links; changed shell syntax; affected Rust package formatting and locked host checks; add focused behavioral regressions |
| `dev` | Local integration checkpoints | Native source-policy enforcement; Rust formatting; canonical CellScript example formatting; all workspace-package Rust checks (including the standalone artifact checker and `cellscript-tools`); checker mutation/Myelin handoff tests; exact-handle CKB-VM/transaction-validation tests; deployment-line receipt/value tests; frozen 0.30 business-corpus inventory and same-transaction anchor; simulator package scenarios; frozen/offline canonical workspace-diamond plus resolve-graph/build-plan and transactional-upgrade schema checks, including byte-identical source locks; both Registry verifiers and their compiler-dependency boundaries; reproducible Registry Type Script build and CKB-VM tests; focused backend quick tests with explicit test owners and nonzero execution, syntax-combination quick audit, parity-gated skill-pack freshness, README-linked CellScript doc Status freshness, local markdown link check, whitespace diff check |
| `ci` | Pull requests and merge readiness; configured CI pushes | Node 22 and native source-policy enforcement; all compiler/checker/adapter/tool tests and clippy; simulator plus CKB-VM package scenarios; standalone-checker dependency and mutation evidence; reproducible Registry Type Script identity plus CKB-VM tests and clippy; Registry API typecheck/tests with compiler-backed and least-privilege artifact workers, Node bundles, and dry-run Worker build; full website behavior/build regression suite; direct full syntax-combination audit; package verification; parity-gated skill-pack/doc freshness; local-link and script syntax checks |
| `backend` | Integration readiness for IR, codegen, assembler, ABI, ELF, or RISC-V behavior | Compiler, artifact-checker, and Fiber tests/all-target clippy; checker dependency boundary; simulator plus CKB-VM package scenarios; native source-policy enforcement; direct full syntax-combination audit, stateful CKB scenarios and separate counter-node acceptance |
| `release` | Nightly/stable release candidates and any production CKB claim | Clean source, strict release-corpus acceptance, and `ci`, a fresh size-gated website WASM rebuild, tooling/docs and VS Code checks, pinned-CKB acceptance harnesses, public builder-contract generation, and mandatory stateful scenario/action coverage; GitHub publication additionally requires the matching version tag |
| `release-quick` | Wrapper compatibility and local compile-only preflight | `ci` plus compile-only production acceptance; not external live/devnet evidence |

`release-quick` is kept for `scripts/cellscript_ckb_release_gate.sh quick`.
Use `release` for any production or external live/devnet claim.

The finance acceptance checks take paired private-node run directories.
The Developer run uses the SDK default and replays its bundles from the
locked sources. The Architect run explicitly requests independent
admission and verifies every authored ELF with its source closure. Also
exercise `check --frozen` and source-only `gen-builder --frozen` on the
affected named artifacts and compare the executable and ABI identities
with the Architect build. For a package deployed with `build --entry-action NAME`,
use `gen-builder --frozen --entry-action NAME` to generate the SDK for the
same executable entry. A requested scenario run must report executed
cases even when its filter selects no compile-only `.cell` files.
Use `cellscript-tools check-finance-migration-assurance` for concentrated
Position migration and `cellscript-tools check-finance-route-assurance`
for the split and unified mixed-pool routes. Use
`cellscript-tools check-finance-inventory-assurance` for direct, child and
Type receipt inventory quotes, and `cellscript-tools check-finance-tick-recovery`
for the concentrated swap and checkpoint fixtures. Add
`--require-position-fee-quotes` to include the four live Position collections
in the same paired acceptance and `--require-price-policy` to check the
historical floor and cap against the signed concentrated swap receipts.
`--require-price-checkpoints` includes that price policy check and checks
the recovered historical prefix through rollback and reinclusion. Use
`cellscript-tools check-finance-fee-assurance` for the governed fee
treasury and extension lanes. Pass `--require-live-claims` for the indexed
collection and adjustment fixtures. These checks require Developer
frozen-source replay and Architect independent production verification
of the exact deployed ELFs, with source verification. Run these checks
for changes to the corresponding settlements or shared admission paths.
`cellscript-tools check-finance-fee-export` applies the same two artifact
admission requirements to offline governed fee exports. Use
`cellscript-tools compare-finance-concentrated-custody` with both
Developer and Architect pairs to compare in-pool and independent
concentrated treasury custody. The command qualifies each pair and
reconstructs the signed history to compare balances at every commitment.
It also compares fee authority, signed orders and resource costs. Pass
`--solvency-output PATH` to save each architecture's balance sheets and
the common economics.
[Finance integration acceptance](reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md#integration-acceptance-criteria)

`ci` and `backend` invalidate cost reports before running the complete compiler
suite once. The cost tests require the selected Rust toolchain's RISC-V target
and `llvm-strip`; the gate independently validates the fresh reports afterward.
Toolchain and report-freshness regressions run inside that suite, without a
separate preflight rerun. Both release modes inherit this check through `ci`.
Missing tooling fails instead of skipping cost tests. The report covers matched Rust parity,
independent byte/cycle ceilings, and bounded action/parameter/group growth;
see the [cost regression contract](CELLSCRIPT_COST_REGRESSION.md).

CI packages the independently publishable `cellscript-artifact-checker` first,
then verifies the `cellscript` package offline with an exact local crates.io
patch. A real crates.io release must preserve that dependency order: publish
and confirm the checker version before publishing the compiler version.

Package-manager changes must preserve the lock-authority regression matrix:
standard SemVer edge cases; missing/stale manifest digests; direct/transitive
source drift; alias and graph-edge identity; optional/default/all feature and
test-only roots; environment override plus CKB genesis binding; moving Git
branches remaining pinned until explicit update; exact offline/frozen cache
use; and bounded external resolvers normalizing to immutable sources without
running during locked builds. Registry API checks also validate the complete
`cellscript-registry-profile-catalog-v1` and prove that only CellScript source
profiles are dependency-resolving.

The v5 lock schema now uses length-framed package source hashes. When a
locked root or dependency matches the earlier unframed digest, verify the
files and revisions against a trusted copy, run `cellc lock` explicitly and
review the resulting diff. Locked and frozen checks never repin on failure.
Dependency resolution still allows ordinary edits to the root package.
After an edit the old digest may no longer be recognizable. Frozen interface
validation separately requires the exact root source hash.

Treat the incremental compiler cache as trusted local build state. The
request binding detects misplaced entries. Anyone with write access can
recompute it. Isolate the cache between trust domains and build from reviewed
sources in a fresh directory for independent evidence. Compilations that
change diagnostic passes bypass persistent reads and writes because the
artifact metadata does not independently record those switches.

Transactional package changes additionally preserve
`cellscript-upgrade-plan-v2`: planning must leave source locks byte-identical,
package-scoped selection must retain unrelated node records, and apply must
reject unknown schemas, tampered plan hashes, stale old locks, source
substitution, downgrade, feature/environment drift, broken interface or layout
evidence, stale builders, and unproven deployment authorization. The receipt
links the resolve-graph and build-plan v1 schemas and records old/new build-unit
and ProtocolBundle input identities. Apply may replace only the planned
`Cell.lock` files; `Deployed.toml`, publication, signing, deployment, and state
migration remain separate gates.

The same Registry matrix covers
`cellscript-registry-ls-idl-interface-v1`: raw ABI schema and size budgets,
SHA-256 binding, executable suffix placement, publish-time rejection cases,
SQL/in-memory Script lookup, byte-preserving canonical and compatibility
responses, ambiguous type-hash rejection, CLI validate/bind/fetch/bundle, and
both compiler-backed and least-privilege verifier outputs. Passing this matrix
does not assert that a Lock Script semantically implements its IDL.

`dev` and `ci` run `cellc fmt --check` against
`examples/language/core/canonical_style.cell`. The formatter's comma-terminated
field form is the canonical checked-in surface; the parser may continue to
accept comma-free fields as compatibility input. The same modes reject raw
`u64` maximum and `MAX - delta` magic literals in the checked NFT, timelock,
atomic-swap, and multi-phase-DAO example pairs; boundary arithmetic must use
their local `U64_MAX` constants.

The native source-policy check also rejects release or version markers in every
tracked or untracked `.cell` filename. Language examples are classified by
semantic purpose under `examples/language/{core,ckb,ownership,verification,collections,batches}`;
version history belongs in the changelog and release notes, not source paths.

The [0.40 capability ledger](CELLSCRIPT_0_40_CAPABILITY_LEDGER.md) covers
38 required entries and one deferred research item. Its release line is
explicit during feature freeze. The corpus binds the ledger and the
contents of its referenced design and evidence files. Independent human
review and review waivers are outside the 0.40 release conditions.
The standalone artifact checker, independent numerical models and
wallet replay retain their existing acceptance criteria.

The 0.30 business-corpus check validates the exact eight-family inventory,
separate evidence-layer statuses, the four-artifact/five-group same-transaction anchor,
and a content digest over every referenced source, fixture, Rust boundary, and
test owner. It runs in `dev`, `ci`, and `backend`; see
[`CELLSCRIPT_0_30_BUSINESS_CORPUS.md`](CELLSCRIPT_0_30_BUSINESS_CORPUS.md).
The structural check accepts an honestly marked candidate. The stricter
`check-business-corpus --release` mode requires an accepted corpus with no
pending release layer.
Both `release` and `release-quick` invoke this strict mode immediately after
checking clean source identity, before running CI or rebuilding artifacts.
Passing the development form does not satisfy release acceptance.

The selected-network evidence is the immutable Pudge manifest and deployment
report under `tests/fixtures/cellscript_0_30_pudge_deployment*.json`. The
business-corpus validator checks their exact two-transaction, twelve-artifact
scope offline. `website/scripts/pudge-release-evidence.mjs verify-release`
additionally queries the selected Pudge RPC, checks the genesis and chain ID,
requires the confirmation depth, and re-reads every live code Cell to compare
its bytes, CKB data hash, Lock, and OutPoint. This is deployment evidence, not
stable package publication or authorization to create a release tag.

Both release modes fail before doing expensive work unless the CellScript tree
is completely clean, including untracked files. GitHub release CI additionally
requires the exact `v<workspace-version>` tag at `HEAD`; a manual release dispatch must name
the same version as the root `[package].version`. The GitHub Release workflow
runs the full `release` gate first, and binary builds plus publication depend on
that job succeeding.

Production CKB acceptance rebuilds the pinned CKB `0.207.0` checkout in a
fresh dedicated Cargo target. That pin resolves `ckb-librocksdb-sys 8.5.4`,
whose `trace_record.h` uses fixed-width integer types without directly
including `<cstdint>`. The acceptance builder therefore sets the exact
`CXXFLAGS=-include cstdint` compatibility contract instead of patching the
clean CKB checkout. The production evidence validator requires both that flag
and `ckb-librocksdb-sys-8.5.4-explicit-cstdint-v1` in
`ckb_runtime_provenance`; changing either is a release-boundary change.

The 0.23 tooling migration is complete. `cellscript-tools` owns the backend,
syntax-combination, skill-pack, tooling-release, CKB production-evidence,
NovaSeal, and Evolving-DOB gate logic. Website data generation is implemented
by Node scripts in `website/scripts/`. Dev, CI, backend, and release gates have
no Python runtime dependency and reject tracked Python source files.
Node-backed CI uses Node 22. After one checked Registry-data generation pass,
the unified gate and manual website workflow both run
`npm --prefix website run build:ci`; that target owns the complete Registry,
playground, visual, homepage, preference, documentation, dist, deploy, Astro
check, and Astro build regression contract. It builds both production and
Pudge Testnet Registry outputs, checks the six shared routes in each, and
requires their generated CSS and JavaScript assets to be byte-identical while
allowing only explicit network authority and admitted-data differences.

The bounded persistent-Type-policy path uses explicit `[[artifacts]]`
declarations and `cellc build/check --artifact NAME`. Its outer witness ABI is
independent of the unchanged single-entry `CSARGv1` encoding. Changes to policy
selection, dispatch, placement, or record validation require the `backend`
gate; CLI and manifest integration also require the ordinary `dev`/`ci`
coverage. Focused codec and CLI tests do not replace those gates. See
[`CELLSCRIPT_POLICY_WITNESS_ABI.md`](CELLSCRIPT_POLICY_WITNESS_ABI.md) for bounds,
selection rules, and the remaining Lock-dispatch boundary.
`metadata --artifact` and `expand --artifact` use the metadata-only selected
policy path; their CLI regression checks pin the same contract and ensure no
machine artifact or sidecar is created during inspection.

The `ci` gate also typechecks/tests `services/registry-api`, builds both Node
entrypoints, performs its Wrangler dry-run build, and runs tests and clippy for
the independent real-compiler Registry verifier crate. `dev` at least checks
that verifier crate. This pins the single `/v1/artifacts` contract, orthogonal
verification/deployment/availability states, generic artifact bundles,
mainnet deployment evidence, additive migrations, worker boundary, and
database/static-object shape to the CLI-generated Registry entry. It is local
service coverage, not evidence
that Cloudflare, R2, Hyperdrive, Neon, DNS, or a production deployment works.
The CLI coverage includes both first-publish admission paths: the explicit
`cellc auth capability submit`, `cellc auth namespace claim`, then
`cellc publish` sequence, and the short-lived `cellc publish --authorise`
browser session in which the private publishing key remains in the local OS
keychain as pending while the CLI polls with a one-time secret, becomes active
only after the server returns the matching key ID, and is removed only after
the server confirms terminal cancellation or pending-session expiry. A local
polling deadline performs a final authoritative read and preserves the pending
key if the result is still pending or unreachable. Completed sessions remain
poll-readable for a bounded 24-hour recovery window. The browser token survives
a same-tab refresh but is cleared after completion or expiry; the website build
runs the fragment-store-refresh-clear lifecycle regression. Browser-session
completion is one atomic admission boundary across
nonce consumption, publishing-key registration, namespace claim/review,
session state, and audit events. API tests cover expiry, wrong browser/poll/
challenge tokens, challenge replay, concurrent completion, conflicting
namespace ownership, review-pending admission, post-expiry terminal reads, and
injected mid-transaction failure. Publisher maintenance additionally uses the capability-signed
`cellc artifact set-availability` path, and `cellc artifact cell-dep` performs a
fresh mainnet liveness check before producing a transaction-builder descriptor.
Independent reproducibility builders use `cellc auth reproducer create`; CLI
coverage verifies that its public enrollment contains an importable P-256 SPKI,
that private PKCS#8 material never appears in JSON output, and that explicit CI
secret files are mode 0600 on Unix and no-overwrite.
Capability registration does not silently claim a namespace;
the claim response must be `active` before the write API accepts a version.
Registry API tests pin both accepted publisher roots: JoyID signatures under
`principal_type = joyid_ckb` and recoverable CKB message signatures under
`principal_type = ckb_secp256k1`. CLI fixtures use the generic
`--wallet-signature` surface; the former `--joyid-signature` spelling remains a
visible compatibility alias and does not define a second request shape.
Explicit `--allow-unverified` and `--allow-quarantined` install choices are
persisted per dependency so the lock refresh and later builds exercise the
same auditable resolver policy.

Both `dev` and `ci` also build the independent
`contracts/registry-type-script` crate for
`riscv64imac-unknown-none-elf`, strip it with the pinned toolchain, verify the
tracked canonical ELF's SHA-256 and CKB data hash, and execute that ELF's
positive and negative lifecycle matrix in CKB-VM through `ckb-testtool`.
The reproducible builder accepts either GNU `sha256sum` or Perl `shasum` and
fails closed when neither SHA-256 implementation is available.
Linux x86_64 additionally requires the fresh build to match the tracked ELF
byte-for-byte. Other build hosts record their host artifact hash and make no
cross-host reproduction claim; the pinned container builder provides that
canonical check there.
Passing this local boundary proves the deployed bytes' behavior and identity;
it does not prove that the code Cell or custody Lock CellDep is live on
mainnet. Production readiness still performs live RPC and confirmation checks.

The full gate reads `scripts/ckb_acceptance_pin.json` and rejects a CKB checkout
whose revision or worktree differs from the pin. Its report binds the CKB
version string, executable SHA-256, source-template hashes, effective devnet
configuration hashes, and genesis hash. Production on-chain acceptance always
rebuilds CKB from that source in a fresh dedicated Cargo target directory and
archives the executable with the report; supplied or cached binaries cannot
satisfy the production gate. It then runs the exact stateful 43-action matrix
and validates every step's commit, spent-input liveness, live outputs, cycles,
serialized size, and occupied capacity. `--stateful-scenarios` remains only as
an explicit option for bounded runs.

The transaction matrix is produced by the native Rust acceptance harness and
is intentionally labelled as recipe-replayer evidence, not generated-builder
output. Separately, the gate runs the public `cellc action build` and
`cellc gen-builder` surfaces for every production action and hashes their
generated contracts. Resource Type Scripts in these local transactions remain
`always_success` fixtures; the report records that this proves verifier
behaviour and transaction shape, not a production passive-resource-identity
deployment.

### Fiber integration evidence

Set `CELLSCRIPT_FIBER_RECEIPT_TRUST_ROOT` to the operator's Ed25519 public
key (32 bytes encoded as 64 hex digits without a prefix) when verifying
workflow receipts. Both the experiment runner and NovaSeal certification
reject the published test key. A missing or invalid key leaves the pass
claim unverified. A signature covers the suite and the execution record,
including its checkout identity. Certification also checks the local Fiber
checkout against the reported revision.

Provision the key file independently of the receipt and its checkout. For
example, in the environment running the verification step, use
`export CELLSCRIPT_FIBER_RECEIPT_TRUST_ROOT="$(cat /etc/cellscript/fiber-operator.pub.hex)"`.
The file contains the public key alone. Replace the example path with the
operator-managed file for that environment.

The no-profile Fiber path has a separate, non-gating acceptance entry point:

```bash
./scripts/cellscript_fiber_acceptance.sh --static
```

For live developer-node regression evidence,
`cellscript-tools fiber-node-experiments --cellscript-fungible-artifact <ELF>`
temporarily installs that exact ELF in Fiber's dev SimpleUDT contract slot and
restores the original fixture before returning. Its report binds the artifact
SHA-256, CKB data hash, byte length and Data2 selector together with clean
CellScript and Fiber revisions. Cached workflow results are reusable only when
all three identities remain exact. The runner defaults to Bruno CLI `1.20.0`
to match Fiber CI; a host-compatibility override must be an exact
`--bruno-cli @usebruno/cli@MAJOR.MINOR.PATCH` value. Bruno, Node, npm, CKB and
ckb-cli versions and the explicit `--bruno-sandbox safe|developer` selection
are report- and cache-bound. The installed ELF's CKB data hash is passed as
`UDT_CODE_HASH`. The router-pay compatibility workspace replaces its final
post-response JavaScript checks with equivalent Bruno declarative assertions;
the overspend rejection, final balances, request count, and synchronization
before requests remain unchanged, and every patched file is listed in the
report. Tracked Fiber state must return to its baseline; runtime-generated
untracked node backups are disclosed separately. If Bruno retains RPC handles
after printing its terminal summary, cleanup is accepted only after a
five-second grace and only when the non-empty suite has reported every request
as `200 OK` with no failed assertion marker. The report binds the expected and
observed request counts, terminal-summary status, timeout status, and exceptional
completion basis. This mode still produces bounded local devnet evidence rather
than a mainnet or operator-identity claim.

Static mode runs the dedicated CKB-VM transaction matrix, adapter tests, and
adapter clippy. It proves only compiler/artifact compatibility; it does not
prove that a Fiber node loaded configuration, advertised an asset, opened a
channel, routed a payment, or settled on chain.

Full mode consumes externally produced `compatibility.json` and
`acceptance.json` reports from a pinned Fiber checkout. It validates exact
revision/fingerprint bindings and requires every declared positive and negative
matrix row. Every completed row and certified topology report must cite a
non-empty regular file beneath an explicit evidence root together with its CKB
Blake2b-256 digest. Absolute paths, parent traversal, symlinks, missing files,
and digest mismatches fail closed. These bindings prove evidence-bundle
integrity, not who produced it. Fiber's native `node_info` exposes a seven-hex
build abbreviation, so full mode also checks the selected checkout's complete
40-hex HEAD. The script does not start, restart, configure, sign for, or stop
operator-owned CKB/Fiber nodes. Until the live matrix is stable and explicitly
promoted, neither `dev`, `ci`, `backend`, nor `release` runs this external
integration boundary.

The ordinary `dev`, `ci`, and `backend` gates do compile the adapter; `ci` and
`backend` also run its unit tests and clippy. This is workspace-code coverage,
not external Fiber lifecycle evidence.

On 2026-07-20, bounded non-gating local-devnet runs passed Fiber's official
`udt-router-pay` and
`watchtower/force-close-with-pending-tlcs-and-udt` collections with the exact
CellScript artifact and generated native configuration. Those observations are
recorded in the roadmap, but do not satisfy full mode because the CKB executable
and Fiber source/build were observed only in a bounded local fixture, no signed
announcement report was captured, and the complete declared matrix was not
produced.

### 0.24 verified-artifact and scenario evidence

The 0.24 development line advances compile metadata to schema 58 and makes a
CKB ELF build a four-file bundle: ELF, compile metadata, canonical verified
lowering record, and canonical source map. Every build validates the bundle,
and the gates separately build, test, lint, and dependency-audit
`cellscript-artifact-checker`. The checker does not depend on the parser,
resolver, IR, optimizer, assembler, or code generator. Its mutation and
malformed-input corpora pin bounded `V2400` through `V2418` rejection classes,
including reachability, stack, ELF, instruction, control-flow, syscall, digest,
and source-map failures.

`dev` runs executable package scenarios with the simulator. `ci` and `backend`
run both simulator and CKB-VM backends and require exact registered runtime
errors for negative fixtures. The v1 runner's multi-step Cell replacement is a
local bookkeeping contract; it does not inject scenario Cells into CKB
syscalls. The existing stateful CKB harness remains the transaction-shaped
oracle.

Registry API coverage keeps generic source/executable/ABI CKB bundles
`hash_bound`. Supplying any verified sidecar requires the complete
metadata/lowering-record/source-map set and dispatches to the least-privilege
artifact worker. A `structurally_verified` checker level records checker
version, policy, and report hash, but remains distinct from source equivalence,
CKB-VM execution, deployment, and chain evidence.

### 0.30 typed CKB runtime-view evidence

The current compiler retains the 0.30 runtime-view contract in metadata schema 82 and binds
`runtime.ckb_runtime_view_contract = cellscript-ckb-runtime-view-v1` plus
`runtime.ckb_runtime_access_provenance_contract =
cellscript-ckb-runtime-access-provenance-v2`. The first
runtime-view tranche adds fixed-width Input, Output, CellDep, HeaderDep,
OutPoint, and Script field reads. The CKB-VM regression uses a nonzero header
epoch and block number, checks occupied/unoccupied capacity arithmetic and
CellDep data hashes, and requires stable fail-closed exits for substituted data
and a one-past-last HeaderDep index. This is executable evidence for the listed
closed fields only; it does not complete the wider 0.30 runtime-view, temporal,
authorization, or release portfolio. The authoritative field and exclusion
matrix is [the 0.30 CKB runtime-view matrix](CELLSCRIPT_0_30_CKB_RUNTIME_VIEW_MATRIX.md).

The additive issue #12 tranche keeps the old raw constructors and
`input_since_at` return type intact while adding distinct HeaderDep temporal
types, opaque and decoded typed-view `since`, all six absolute/relative
block/epoch/timestamp domains, checked raw decoding and narrowing, explicit raw
conversions, and canonical epoch-fraction comparison. Its CKB-VM regression
includes exact wire vectors for all six domains, a helper-call ABI round trip,
packed-order counterexamples, rationally equivalent fractions, reserved and
metric flag rejection, scalar/timestamp bounds, and malformed fraction
rejection. It also covers checked `EpochDuration` construction and EpochNumber
addition/subtraction, including 24-bit overflow and underflow rejection. The
same regression checks exact 208-byte full-header decoding of block number and
millisecond timestamp, including their typed-domain separation. See the
[typed CKB temporal-domain contract](CELLSCRIPT_0_30_TEMPORAL_DOMAINS.md) for
the implemented and deferred rows. `W3012` and its LSP workspace edit cover
raw-compatible source migration; current package-interface v7 binds the
temporal constructors, checked decoders, domains, fixed representation, and
migration identity, and the Registry API admits only the current shape. This evidence
is mirrored by formatter, VS Code, generated-builder, locked package, WASM,
Playground, and six-family business-fixture checks. The canonical browser
summary build is 560,647 bytes gzip. Full candidate gates and independent
review are still required to close the temporal issue or the release gate.

Lowering record v12 specializes those five HeaderDep reads. `dev` and `ci`
require the standalone checker to match runtime-access provenance and typed
calls to the final `LOAD_HEADER_BY_FIELD`/`LOAD_HEADER` syscall number, field
selector or RawHeader offset, SourceView kind/index, 8/208-byte request and
response checks, and errors 44/45/4. The rebound mutation suite changes each
of those record and instruction boundaries. The backend must also clear
schema-size facts between generated functions so one helper cannot suppress
another helper's length guard.

The same lowering record version binds `script::hash` to its typed
`Hash/u64/[u8; N] -> ScriptHash` path and decoded runtime helper. `dev` and
`ci` require CKB-VM differentials against `ckb-types`, the 459-byte args bound,
the exact 53-byte Molecule prefix and offsets, all four admitted hash types,
the bounded Blake2b call, error 72, and hash-rebound checker mutations.

Metadata schema 82 additionally binds the existing
`cellscript-ckb-sighash-all-zero-lock-v1`. Reviewers must check the current
input Script-group scope, complete first-lock zero transform, witness order,
`SighashAllDigest` type, and all four resolved unsigned bounds together. The standalone
checker compares these records with typed call operands and runtime access
provenance. `tests/sighash_zero_lock.rs` supplies the pinned `ckb-sdk-rust`
differential and adversarial bound/mutation cases. This evidence admits only
the all-zero lock-placeholder domain; the generic `env::sighash_all(source)`
and prefix-preserving multisig construction remain outside this contract.

The exact-handle tranche adds `ExactScriptHandle` as a 202-byte fixed ABI
value and three role-specific runtime requirements. `dev` and `ci` must retain
type/IR/metadata/LSP/syntax coverage, standalone-checker rebound mutations,
the pre-signing transaction validator cases, and the real CKB-VM cases in
`tests/exact_script_handles.rs`. The positive cases bind the complete handle
hash, compiled witness parameter position, full Lock/Type Script identity, and
verifier CellDep data hash. Negative cases mutate each fixed identity region,
Script args, parameter order, transaction indexes, and the selected artifact;
runtime substitutions must exit with stable code 70 and metadata-evidence
substitutions must make `cellc tx validate` fail. A runtime-selected expected
handle hash, legacy numeric source index, or unknown helper target must reject. See
[the exact Script handle contract](CELLSCRIPT_EXACT_SCRIPT_HANDLES.md).

The bounded output tranche adds
`cellscript-bounded-output-plan-contract` and the `CSBPLv1` fixed-element
codec. `dev` and `ci` must retain native authoring and simulator coverage,
generated-builder 0/1/N and malformed-codec cases, transaction-validator and
CKB-adapter concrete-output binding, standalone-checker rebound mutations, and
the shared CKB-VM corpus. The production acceptance validator additionally
requires the stateful live-node corpus and binds its fixture digest, unique
deployed ELF, ordered GroupOutput indexes, commits, rejection codes, and Cell
liveness. See
[the bounded output plan contract](CELLSCRIPT_BOUNDED_OUTPUT_PLAN_CONTRACT.md).

The deployment-line path adds the canonical
`cellscript-deployment-line-receipt-v3` chain and `CSLINv1-fixed-386` value.
`dev` and `ci` execute its initial, additive-upgrade, breaking-change,
same-version replay, stable-Script, stale-predecessor, yank, and data-hash
rejection cases. The same gates compile the distinct `ckb-type-hash` profile
and require the standalone checker to bind it to `deployment_hash_types =
["type"]`, while the default `ckb` profile remains `["data2"]`. `dev` and
`ci` additionally check standard TYPE_ID admission
creation/replacement, exact active admission/code Cell data, mandatory
`ckb-type-hash` ProtocolBundle binding, and direct CellDep positions. The CKB
adapter covers node-backed admission/code Cell liveness and refuses the
ready-to-sign state after any network, out-point, Lock, Type, data, or position
substitution. Fixed `DeploymentLineHandle` source/ABI values and the three
role-specific helpers cover the bounded exact-line runtime boundary. The gates
retain compile-time full-handle hashes, exact `CSARGv1` witness positions, both
direct CellDep positions, active admission data, exact code data, selected full
Script identity, standalone-checker rebound mutations, and real CKB-VM
negatives under error 71. Compatible interface-selected/open handles remain
outside this exact-line contract. See
[the deployment-line handle contract](CELLSCRIPT_DEPLOYMENT_LINE_HANDLES.md).

### Semantic-foundation evidence

Current metadata schema 82 binds lowering v16 and typed semantics v19, semantic
foundation v8 and source maps v4. The foundation records a bounded provenance
DAG, entry selection, role binding, Cell disposition, enforcement-classified
claims, operation nodes and layered semantic IDs. The standalone checker
recomputes these records and their metadata/bundle bindings independently of
the frontend.
Fixed-Cell tables cross-check source, ordinal, local identity, schema and
Script-group membership against roles and provenance. Real VM regressions
exercise nonzero Type/Lock groups, extra group Cells, mixed CellDep forms and
the input-witness/output-only placement boundary. These records do not claim
complete syscall dataflow equivalence.
Typed semantics v16 carries explicit `trusted-external` verifier records.
These are acceptable only when the same typed entry contains the ordered
CellDep-load, exact data-hash check, and EXEC or SPAWN/WAIT delegation sequence,
the manifest claim matches exactly, and
`compiler_proves_internal_semantics = false`. Raw or undeclared external calls
remain production blockers.
The target and constraints records additionally bind
`minimum_vm_version = 2`, `riscv_isa = "rv64imac_zbb"`, and a profile-specific
deployment hash type: `["data2"]` for `ckb`, or `["type"]` for the distinct
`ckb-type-hash` upgrade-line profile. The independent checker rejects any
bundle that weakens or swaps this generated-artifact deployment contract.
Constraints metadata is schema 4.
Executable `require`/`enforce` claims additionally bind canonical condition
text to one condition-provenance node, the ordered typed success/failure
branch, and the exact fail-closed runtime error. Mutation tests reject broken
node, branch, and error links; differential tests require equivalent ordinary and explicit-group `require`
conditions to retain the same semantic projection.

`cellc expand [INPUT]` renders this foundation for review; `--json` emits the
canonical foundation object. The human rendering is deterministic but is not
a hash boundary. Source paths and spans live only in source-map v4, while
source bytes have a separate `SourceDigest`.

Edition 2027 is the only supported source edition; that status is not a grammar
freeze or release claim. Its `cellscript-source-semantics-2027-0.33-authoring-v18`
frontend uses the shared value/declaration/statement kernel and authoring grammar.
Entry parameters have explicit source prefixes and named Cell outputs use inline
ports. Ordinary modules may contain multiple actions/locks; those source
declarations do not create runtime dispatch.
Single-entry artifacts use the ordinary witness contract and explicit
persistent Type policies use their separately versioned dispatch. A Type
group artifact selects `action` declarations. An explicit Lock-group artifact
selects an ordinary `lock` declaration. Both use the ordinary body and `require` grammar. Fixed Type group
coverage binds exact counts and requires exhaustive lifecycle dispositions.
Action-defined coverage follows the checks in the action body. Lock group
entries enforce their authorization scope. The checker records explicit
provenance and metadata-only audit classification as described in
[`CELLSCRIPT_AUTHORING_GRAMMAR.md`](CELLSCRIPT_AUTHORING_GRAMMAR.md).
Parser, formatter, LSP, checker mutation, cross-frontend identity, WASM-source,
and syntax-combination checks are part of ordinary `dev`/`ci` closure. These
gates also execute the focused `cellscript-schema-change-plan-v2` and
`cellscript-schema-acknowledgement-v2` lifecycle. The fixture adds
`approval_nonce`, rejects its implicit preservation with `SACK1001`, admits an
explicit constant reset, rejects receipt/content and relation drift, and proves
that canonical formatting does not alter the plan identity. The CLI test runs
plan, receipt creation, verification, and stale verification against Edition
2027 packages. These receipts do not satisfy state migration, interface
compatibility, or deployment authorization.

These checks do not freeze the proposed 1.0 grammar or satisfy the RFC's later
acceptance and release gates.

### 0.25/0.26 predecessor language and typed-semantics evidence

The 0.26 implementation advances compile metadata to schema 62 and constraints
metadata to schema 3. The compiler
gate now checks the generated executable-surface matrix, bounded generic value
instantiations, explicit visibility and canonical public interfaces, six-axis
interface compatibility, and Registry interface/hash admission. CKB ELF
lowering uses `cellscript-verified-lowering-record-v4`, embedding the canonical
`cellscript-typed-semantics-v3` record.

The standalone checker remains parser/resolver/codegen-independent. Its
mutation corpus extends the stable boundary with `V2419` for malformed or
inconsistent typed semantics and `V2420` for typed-record/hash/lowering/machine
binding failures. The compiler, syntax audit, editor extension, and Playground
must agree on generics, abilities, patterns, visibility, bitwise/shift syntax,
borrows, and labeled loop control before the branch can claim gate closure.

On the 0.30 line, issue #23 adds `fixed_value` source normalization, derived
aggregate abilities, cross-package public templates, canonical generic
interface compatibility, Registry admission, and independent interface-hash
validation to that parity obligation. Its acceptance requires all three
`dev`, `ci`, and `backend` modes.

### Nightly 0.22 compiler evidence

The `nightly-0.22` line adds compile-time callable-effect contracts and
transaction-local terminal-flow evidence. These remain inside the existing gate
modes; they do not create a new gate command:

- `dev` and `ci` reject underdeclared `fn` effects, including transitive calls
  through source-authenticated package imports.
- invariant `reads` and aggregate operands share the closed `SourceView` /
  typed-target model; parser, type checking, IR, ProofPlan, formatter, and
  xUDT helper selection no longer reparse source-view strings independently;
- canonical 0.22 flows use an enum-backed state field, exactly one `initial`
  state, at least one `terminal` state, and no outgoing terminal edge;
- terminal discharge is currently only `terminal-by-output-state`, backed by
  generated state-transition checks and emitted as `checked-runtime` ProofPlan
  evidence;
- every ProofPlan record carries exactly one evidence tier:
  `checked-static`, `checked-runtime`, `runtime-helper-required`,
  `builder-evidence-required`, `metadata-only`, or
  `chain-evidence-required`;
- `--production` rejects `metadata-only` records whose invariant, terminal, or
  assert/check/enforce/require/validate/verify naming claims executable
  enforcement;
- legacy flows without initial/terminal declarations and numeric state fields
  remain accepted for migration, but metadata carries explicit audit warnings;
- none of this metadata proves that every live on-chain Cell eventually reaches
  a terminal state. `release` still requires exact-artifact and chain evidence
  before a production claim.

Metadata schema `54` carries declared/inferred/effective function effects, the
initial, terminal, discharge, state-model, and audit-warning fields for flows,
the canonical evidence tier on ProofPlan, flow, and function metadata, and
typed transaction-view handle records under
`runtime.transaction_view_handles`, `runtime.borrow_regions`,
`runtime.capability_proofs`, plus
`types[].validity_predicates`. Handle records must remain
`ownership = read-only-view`, carry `lifecycle_authority = false`, and report
checked-static typing plus checked-runtime read evidence.
Consumers must reject unsupported schema versions instead of silently dropping
these fields.

Schema 55 additionally carries
`runtime.fungible_type_group_entry`. That record is present only for the
dedicated, payload-free `fungible-type-group-v1` compilation path and binds the
selected type, 16-byte field, runtime helper, witness policy, the legacy
32-byte input-Lock authority and tagged 33-byte input-Type-Script authority,
and the unauthorised non-empty/conservation contract.
Ordinary action compilation must not emit it.
The current authoring-v18 candidate selects it through structured IR entry
provenance and reports its conditional rule in `selected-profile-invariant`
and `selected-profile-aggregate` records. Native validation rejects relabeling
that owner-or-conservation condition as checked unconditional source equality.

Concrete payload enum evidence is top-level under `enum_layouts`. Every record
pins the one-byte tag, packed variant field offsets, encoded width, storage
class, ownership, and ABI. Non-linear values use fixed bytes. Pure-helper
returns up to 16 bytes use the `a0`/`a1` register-pair ABI. Wider payloads use
the [caller-owned result buffer](reports/0.40/FIXED_SUM_RESULTS.md) for the
entire tagged encoding. The independent checker compares the metadata
catalog with typed declarations and verifies return and receive copies.
Enums containing a
Cell payload are local-only linear handles and cannot cross storage or entry
ABI boundaries. Dynamic, recursive, and generic payload ADTs fail before IR.
Quick syntax coverage pins exhaustive matching, dynamic rejection, and
arm-local linear discharge through the three `SCA-BUG-0.22-PAYLOAD-*` classes.

ProtocolGraph participant roles remain a derived audit view, never a verifier
or authorization condition. `actions[].protocol_role_candidates` preserves
the source of each candidate. A direct Address equality in a verification
predicate wins over witness/entry-witness or `lock_args` bindings, which win
over participant-like Address field names. Every candidate must carry
`evidence_tier = metadata-only` and `authorization_proven = false`; the
metadata validator rejects a `protocol-role` ProofPlan category. Graph edges
publish `role_source_used`, all candidates, and deterministic
`PG-ROLE-MISSING`, `PG-ROLE-WEAK-FIELD`, or `PG-ROLE-CONFLICT` lints. The quick
syntax gate pins the overclaim and conflict boundaries with the two
`SCA-BUG-0.22-PROTOCOLGRAPH-*` classes.

The top-level `capability_registry` is a closed, versioned audit contract.
Every `types[]` record carries the matching `capability_set_version`.
Composite operations emit `runtime.capability_proofs` with required, provided,
entailed, missing, identity-condition, capability-set-version, and
entailment-version fields. `destroy` is accepted by `consume + burn` (or a
labelled legacy compatibility alternative); `replace_unique` requires
`replace + identity-preservation`. Gates reject missing authority and any
attempt to borrow authority from another container/resource type. Quick syntax
coverage pins this with `SCA-BUG-0.22-CAPABILITY-OVERGRANT` and
`SCA-BUG-0.22-CAPABILITY-TRANSITIVE-GRANT`.

Bounded invariant quantifiers are finite-source declarations. Their ProofPlan
records use `bounded-source-quantifier`, identify the closed source view, and
record scan complexity, field reads, runtime cardinality, vacuous `forall`
status, and `u64` count overflow policy. Until a selected entry emits the named
bounded scan helper, their tier is `runtime-helper-required`, never
`checked-runtime` or `metadata-only`.

The explicit `ckb::require_bounded_cell_dep_data_hash` operation is a narrower
checked-runtime exception, not an automatic promotion of arbitrary
quantifiers. It has a compile-time `1..=64` bound, emits a real resolved
`Source::CellDep` `LOAD_CELL_BY_FIELD(DATA_HASH)` loop, and is covered by
positive/missing-dependency CKB-VM cases. Out point, dep type, and original
DepGroup identity remain manifest/builder evidence.

Bounded Cell collections use the same finite-evidence rule. In 0.26, the
ownership checker and backend promote only two fully specified shapes to
`checked-runtime`: fixed-width `input cells: BoundedCellSet<T, N>` discharged
once by `consume_each` over the exact current Type Script `GroupInput`, and a
fixed-width `witness plans: BoundedList<P, N>` whose one complete create
template per element is verified against the same relative `GroupOutput`.
Metadata records the versioned runtime contracts
`bounded-type-group-inputs-v1` and `bounded-output-plan-v1`, runtime-observed
cardinality, exact plan/output count, per-element predicate execution, output
data/lock checks, and the on-chain capacity floor.

The plan codec is `CSBPLv1\0 || u32_count_le || fixed_width_elements`; its
maximum encoded size is 4084 bytes so the surrounding `CSARGv1\0` entry payload
fits the 4096-byte wrapper buffer. Bounded bodies may update only mutable outer
numeric accumulators with `+=`, in addition to pure `require` predicates and
the single create template. The gate has production-policy and CKB-VM vectors
for zero/one/N/N+1 cardinality, malformed data and codecs, predicate failures,
output count/order/data/lock/capacity mismatches, and the four checked 0.26
business examples.

Every other bounded shape remains registered fail-closed. Dynamic or recursive
elements, non-input sources, custom output identities, incomplete templates,
missing explicit locks or capacity floors, and arbitrary body mutation return
runtime error 24 in permissive artifacts and are rejected before codegen with
E2105 under `--production` or `--deny-fail-closed`.

More generally, production treats every selected consensus-relevant ProofPlan
`gap:*` status as a hard blocker. This includes runtime-helper, builder-evidence,
and metadata-only gaps. Builder output/capacity evidence is construction data,
not a substitute for a verifier check.

Type validity uses one evidence contract across parser, type checking, IR,
metadata, ProofPlan, codegen, formatter, and LSP. A pure field predicate is
`checked-runtime` only when a concrete constructor/create instruction emits a
fail-closed guard before the output instruction on every selected create path.
`create_paths_selected` and `create_paths_checked` make partial coverage
auditable; partial, signature-only, or update paths without that lowering are
`runtime-helper-required`, and production gates must not promote them. Literal
`true` predicates may be `checked-static`.
`env::block_number()` is never treated as a compiler constant or an ambient
CKB-VM syscall: its record names both
`environment:env::block_number` and
`builder:header-dep-block-number-evidence`, with
`builder-evidence-required`. Every other `env::*` read fails closed. The quick
syntax audit requires positive evidence records and the unknown-environment
negative seed through `SCA-BUG-0.22-VALIDITY-EVIDENCE-MISSING` and
`SCA-BUG-0.22-VALIDITY-ENV-UNKNOWN`.

Explicit borrow blocks are a checked-static compiler contract. Each
`runtime.borrow_regions` record must use canonical `View<T>`, declare
`storage = none` and `abi = none`, and require callee lifecycle and process fact sets to be empty with a dedicated `&T` parameter. The matching `borrow-region`
ProofPlan entry records escape and root-lifecycle rejection. Quick syntax
coverage pins effect compatibility, escape rejection, and crossing
`consume`/`destroy` through the three `SCA-BUG-0.22-BORROW-*` classes.

## Command Cheatsheet

```bash
# Lightweight ordinary commit/push checks
./scripts/cellscript_gate.sh commit

# Local integration checkpoint
./scripts/cellscript_gate.sh dev

# Default CI/PR gate
./scripts/cellscript_gate.sh ci

# Strict compiler-contract gate for backend work
./scripts/cellscript_gate.sh backend

# Release-facing CKB production gate
./scripts/cellscript_gate.sh release

# Compile-only release preflight; not external live/devnet evidence
./scripts/cellscript_gate.sh release-quick
```

For scripted gate wrappers, the global `--json` flag selects one command result
on stdout for either success or failure. Structured failures carry their
category and exit code in addition to source ranges and diagnostic codes.
`--message-format=json` remains a hidden deprecated alias for compatibility.

`cellc protocol bundle check` is the deterministic offline multi-Script
composition check. Its input and report schemas, artifact admission boundary,
stable conflict codes, and deliberately unexecuted runtime evidence are defined
in [CellScript ProtocolBundle v1](CELLSCRIPT_PROTOCOL_BUNDLE.md). Focused bundle
tests do not replace `dev`; runtime-adapter, CKB-VM, and chain evidence remain
outside the current command.

`cellc protocol bundle replay` reproduces one or more Developer bundles
from locked local sources. Each report checks the bundle's entry,
deployment, builder and transaction claims. Architect and production
checks use the independent admission route.
[Developer CLI replay](CELLSCRIPT_PROTOCOL_BUNDLE.md#developer-admission-from-locked-source)

On the 0.32 development branch, `--open-admission OPEN_JSON` additionally
recompiles frozen source packages, independently checks every admitted Script/verifier
member and compares the complete supplied transaction with the bundle skeleton.
It produces the same report as the private native admission API. Input format,
bounds and claim limits are in the
[open-handle design](CELLSCRIPT_OPEN_HANDLE_DESIGN.md#cli-and-generated-witness-transport).
This option performs no signing, network resolution or VM execution. Profiles
include Type-policy, single Type/Lock entries and parameterless spawned verifiers.
Verifier admission independently checks the actual unconditional SPAWN/WAIT
machine path after membership; the report still does not claim child execution.
`gen-builder` emits Lock declarations and transports either nominal handle class
through the same canonical witness codec. Changes
to its runtime helpers require the backend gate; merge-readiness still requires
the complete `ci` gate.

Ordinary action/Lock entry payloads also have metadata-driven generated
TypeScript encoders. Lock-only packages execute their own codec tests and
explicitly skip action-only tests; manifest generation alone is not execution
evidence. See the [generated entry witness contract](CELLSCRIPT_GENERATED_ENTRY_WITNESSES.md)
for argument ownership, finite encodings, declaration typing and focused checks.

The experimental #80 instance extension uses the same CLI option with the
separate `cellscript-protocol-instance-admission-input-v2` request schema.
Its 848-byte instance policy, 1768-byte selection and 208-byte committed
consumer configuration do not reinterpret the old root or witness formats.
Native/CLI/generated-builder/SDK parity must include actual signed all-group
execution, a rejecting peer and post-signing substitutions. Machine changes
also require independent rebound-hash mutation coverage and the `backend`
gate. The accepted application, maximum-resource and `dev`/`backend`/`ci`
evidence is recorded in the [instance-policy ledger](CELLSCRIPT_INSTANCE_POLICY.md)
and its linked immutable acceptance inventory.

The old release wrapper remains supported:

```bash
./scripts/cellscript_ckb_release_gate.sh quick  # delegates to cellscript_gate.sh release-quick
./scripts/cellscript_ckb_release_gate.sh full   # delegates to cellscript_gate.sh release
```

## Lower-Level Components

Use these only when you need a focused failure:

```bash
./scripts/cellscript_syntax_combo_audit.sh quick
./scripts/cellscript_syntax_combo_audit.sh ci
./scripts/cellscript_strict_backend_audit.sh quick
./scripts/ckb_cellscript_acceptance.sh --production --stateful-scenarios
```

The backend quick runner is limited to dev and standalone diagnosis. It runs
seven focused commands against their actual owners:

| Contract | Rust test owner |
| --- | --- |
| ELF entry stack preservation | Compiler library, `codegen::assembler` |
| Emitted instruction surface | Compiler library, `codegen::assembler` |
| Conditional branch relaxation | Compiler library, `codegen::assembler` |
| Frozen backend shape budgets | `tests/examples.rs` |
| Enum match rejection | Compiler library, `compile_pipeline` |
| Lowering preservation | Compiler library, `compile_pipeline` |
| Byte-string boundaries | Compiler library, `tests/frontend_boundaries.rs`, `tests/lsp_responsiveness.rs` |

Each selected target must report executed, passing tests. A zero-match or
all-ignored target fails even when Cargo exits successfully. The report records
actual test counts and command outcomes, without claiming a feature inventory.
CI/backend already run these Rust tests in the complete suite and therefore do
not call this runner. They call the full syntax audit directly; backend also
calls stateful CKB acceptance directly before the counter-node case. Distinct
feature, release-target, ignored-resource and external-package checks remain.

`./scripts/cellscript_0_14_scope_audit.sh` is a historical standalone audit
from the 0.14 release line. It is not invoked by any current gate mode and is
retained for manual 0.14-compat debugging only; it is not part of the 0.21
release-evidence boundary.

The following ecosystem/bridge scripts are standalone manual tools that are
**not** wired into any gate mode and are **not** part of the release-evidence
boundary. They require sibling or explicitly selected external checkouts and
runtimes, and are documented in their respective guides for focused, opt-in
use:

- `./scripts/cellscript_ckb_ecosystem_reuse_gate.sh` — CKB-ecosystem reuse
  checks; see `docs/CELLSCRIPT_CKB_ADAPTER.md`.
- `./scripts/cellscript_ckb_adapter_acceptance.sh` — adapter acceptance against
  a sibling CKB checkout; see `docs/CELLSCRIPT_CKB_STD_COMPAT.md`.
- `./scripts/cellscript_ls_idl_upstream_acceptance.sh` — exact-pinned LS-IDL
  derive, client, and example-script compatibility, including the actual
  upstream Rust client calling the Registry compatibility handler, unmodified
  upstream RISC-V builds, LS-IDL-bound ELFs, and example CKB-VM execution; see
  `docs/CELLSCRIPT_LS_IDL_REGISTRY_PROFILE.md`.
- `./scripts/cellscript_cellfabric_bridge_smoke.sh` — CellFabric bridge smoke
  test; see `docs/CELLSCRIPT_CELLFABRIC_BRIDGE.md`.

These must not be described as gating evidence, and passing one does not imply
any release-gate mode passed.

Passing one component does not imply the corresponding higher-level gate passed.
For example, CKB acceptance proves selected transaction behavior, while the
syntax-combination audits and focused Rust tests exercise their stated
compiler-layer cases. None establish a broader feature or runtime proof.

## Artifact Reports

The gates write machine-readable reports under `target/`:

- `target/syntax-combo-audit/`
- `target/cellscript-strict-backend-audit/` (dev/standalone quick tests only)
- `target/ckb-cellscript-acceptance/`
- `target/cellscript-backend-shape/`
- `target/cellscript-schema-manifest/`

These directories are local working storage, not the durable release archive.
Managed syntax, backend-quick, and CKB-acceptance streams retain the latest
three runs of each supported mode by default and publish a small `latest-<mode>.json`
index containing the full report path, SHA-256, size, and status. Set
`CELLSCRIPT_EVIDENCE_KEEP_RUNS=all` when an external archiver needs every local
run, or set it to an integer from 1 through 128 to choose another bound.

Successful syntax-combination runs retain `report.json` and `report.jsonl` but
remove deterministic case sources, formatter copies, assembly, metadata, and
their redundant incremental cache. Failed runs and explicit `repro` runs keep
those intermediates. `CELLSCRIPT_KEEP_GATE_WORKDIRS=1` preserves them during a
debugging session. CKB production acceptance keeps the full report, verified
artifacts, sidecars, generated builder contracts, archived pinned CKB binary,
configuration, and logs, but removes the fresh Cargo build target and the
stopped node database. Byte-identical acceptance files within and across
retained runs are hardlinked after their SHA-256 identities match; report paths
and bytes do not change.

For release evidence, archive the reported files outside `target/` and keep
their JSON paths in the release checklist rather than copying long logs into
review threads. The four-file verified-artifact bundle and evidence validation
semantics are unchanged by local retention.

## CellScript Build Report

`scripts/ckb_cellscript_acceptance.sh --production` emits
`cellscript_build_reports` inside `target/ckb-cellscript-acceptance/` reports.
This is the exact-artifact bridge between compiler output, ELF ABI evidence,
and live CKB code-cell evidence. It does not replace the acceptance report,
production gate, or ELF entry ABI gate; it binds their artifact identities
together.

The top-level index is:

```text
cellscript_build_reports {
  schema = "cellscript-ckb-build-report-index-v0.20"
  status = "passed"
  artifact_count
  target_profile = "ckb"
  vm_profile = "ckb-vm"
  artifact_format = "riscv64-elf"
  artifact_hash_algorithm = "ckb-blake2b256"
  requires_exact_artifact_hash = true
  requires_elf_entry_abi_gate = true
  requires_live_code_cell_data_hash_match = true
  reports = [CellScriptBuildReport]
}
```

Each `CellScriptBuildReport` row records:

```text
CellScriptBuildReport {
  schema = "cellscript-ckb-build-report-v0.20"
  name
  kind
  source
  original_source
  example
  entry_flag
  entry
  target_profile = "ckb"
  vm_profile = "ckb-vm"
  artifact_format = "riscv64-elf"
  artifact_path
  metadata_sidecar
  artifact_packaging
  artifact_size_bytes
  artifact_hash_algorithm = "ckb-blake2b256"
  deployable_elf_hash
  artifact_sha256
  deployment_hash_type_used_by_gate = "data2"
  verify_artifact_status = "passed"
  verify_target_profile = "ckb"
  elf_entry_abi_status = "passed"
  abi_trailer_stripped = true
  onchain_deployments
}
```

For full devnet acceptance, every row must have at least one
`onchain_deployments` entry whose `live_code_cell_data_hash` equals
`deployable_elf_hash`. Compile-only production evidence keeps
`onchain_deployments` empty and is therefore not external release evidence.

Package identity must carry the same codec boundary explicitly. `Cell.lock`
`[package_build]`, `Deployed.toml` `[build]`, deployment records, and generated
builder identity checks include `cell_data_codec_manifest_hash` alongside
`artifact_hash`, `metadata_hash`, `schema_hash`, `abi_hash`, and
`constraints_hash`. Registry and builder verification fail closed when this
hash is missing or disagrees, so raw cell-data layouts cannot be hidden behind a
Molecule-only schema identity.


## Resolving scheduling conflicts

Use [scheduler-plan](CELLSCRIPT_SCHEDULER_HINTS.md) with the CKB profile.
The source report cannot certify parallel execution. Test concrete resolution
with `cargo test --locked -p cellscript --test cli cellc_scheduler_plan -- --test-threads=1`.
The [Myelin contract](CELLSCRIPT_MYELIN_HANDOFF.md) requires an independent
consumer pin and authenticated binding before admission.

## Source grammar pairing for authoring-v18

Run the compiler, editor and browser with the same grammar identity.
The native and browser parsers reject implicit destruction policies and
the retired capability verb. Check explicit policies with the current
capability registry and entailment version 2. ProofPlan assurance uses
`--primitive-strict 0.16`. CKB source assurance uses
`--primitive-strict 0.18`. Both use the current grammar.

`cellc language-contract --json` describes the selected compiler's actual
source semantics, edition, pinned identifier Unicode tables and source byte
limit. It reads no package and runs no gate. Native LSP initialization exposes
the same record at `capabilities.experimental.cellscript`; the browser compiler
exports `source_language_contract_json`. Tooling must compare source semantics,
rather than infer grammar compatibility from an unchanged Cargo version.

For mapped requirements also compare `failure_abi` with
`cellscript-failure-abi-v1`. The base source identifier alone cannot
establish this capability. Regression owners include `lock_artifacts`,
`trusted_external`, `artifact_checker`, and `cost_measurement`.
Their VM and machine checks apply to the native compiler. The browser
summary does not certify machine execution.

The website step in CI runs the distributed WASM through all three metadata
entry points using the native quote, batch schema and syntax fixtures.
It checks wide results, mapped failures, record kinds and encoded field
widths, including rejection of dynamic encodings and incomplete matches.
The release rebuild must leave both `website/public/wasm` and
`website/src/data/compiler-artifact.json` clean. The worker uses the latter
to address the bundle by its content hash.

The 0.40 editor and playground must use authoring-v18 snippets and reject a compiler
with a different source contract. This does not claim target execution,
publication, deployment or production acceptance. Component builds and focused
behavioral checks retain their own evidence; they do not replace gates.
