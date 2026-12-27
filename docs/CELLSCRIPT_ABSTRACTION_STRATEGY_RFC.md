# RFC — CellScript abstraction strategy

**First implementation on 0.42 · RFC dated 27 December 2026**

Tracking and discussion · [#195](https://github.com/CellScript-Labs/CellScript/issues/195)

The [acceptance record](reports/0.42/ABSTRACTION_ACCEPTANCE.md) links
each requirement to a result. The [measurements](reports/0.42/ABSTRACTION_MEASUREMENTS.md)
include the original controls, failed trials and residual costs. The
proposal and its initial observations below retain their original scope.

**Decision rule.** Use one standard for adding and evaluating an abstraction.
The author should state each business decision once. The compiler should
preserve the decision, show who enforces it and remove avoidable work.
A reviewer should be able to tell which guarantees were gained, what remains
an assumption and how each cost changes with the workload.

This RFC covers the language, standard library, compiler, independent artifact
checker, builders and transaction composition. It proposes a first implementation
on existing constructs. It makes no release commitment and introduces no syntax,
optimization controls, on-chain records or changes to the current artifact ABI.

## Why this decision is needed

CellScript already has a [single compiler policy](../src/optimization_policy.rs),
[separate resource budgets](CELLSCRIPT_COST_REGRESSION.md) and a
[Recipe model](CELLSCRIPT_RECIPE_DESIGN.md) for composing actions. The
[earlier cost decisions](CELLSCRIPT_0_31_COST_DECISIONS.md) require review
of each metric. The missing connection is between an author's rule and
the decisions these tools support. A lower cycle count alone cannot tell
an author whether the same payment was checked, whether a new feature
saves manual work or whether all required outputs can coexist.

Adoption would require one short record for each proposed abstraction.
Name the repeated decision or likely mistake, show the explicit control,
identify the enforcing layer for every promise, specify the budgets and
record the decision against the six criteria below. Start with successor
relations, result representation, bounded scans and transaction composition.
Use the findings to decide which future changes belong in the language.

## A running example

A rollover increments the amount stored in a Note. The author wants every
other field, the Lock, the Type Script and capacity to stay the same. The
[existing successor test](../tests/authoring_replace.rs) expresses the rule in
one place.

```cellscript
module authoring_replace::rollover;
pub resource Note has store, replace, relock { owner: Address, amount: u64, }

pub action roll(input note: Note, output next: Note) {
    replace note -> next {
        data = same except { amount = note.amount + 1, };
        lock = same;
        type_script = same;
        capacity = same;
    }
}
```

| Question an author should be able to answer | Required explanation |
| --- | --- |
| What did I decide? | Increment `amount` and explicitly preserve the three envelope properties. |
| What work did the compiler take over? | Expand the concrete schema, preserve `owner`, bind the predecessor and successor and check disposition on each successful path. |
| What must the Script check? | The proposed output must satisfy the resolved field and envelope obligations at the selected coordinates. |
| What remains outside this relation? | Whole-group coverage comes from the artifact. Business identity, spending authority and payment to another party need their own rules. The builder must supply valid concrete Cells. |
| What changes on upgrade? | A schema change can change the implicit field set. Apply the [schema review contract](CELLSCRIPT_SCHEMA_ACKNOWLEDGEMENTS.md) and evaluate migration separately. |

A partial order fill illustrates the next boundary. The order successor can
record that some quantity was filled. The maker still needs a payout of the
right asset to the right destination. The review must identify the Script
group checking that payout, the output it checks and any remaining builder
assumption. A matched successor alone cannot discharge the payout.

## Where an abstraction belongs

Start with a concrete error the abstraction prevents or a decision authors
currently repeat. Choose the narrowest layer that can express and enforce the
rule. Record the explicit alternative, the new guarantee, a failing example,
the affected users and the cost for a program that never uses it.

| Class | Examples | Primary owner and contract | Acceptance question |
| --- | --- | --- | --- |
| Compile-time expression | Argument labels, named bounds, eligible generic helpers | Frontend and IR resolve meaning and preserve evaluation order. Record whether erasure is unconditional or needs specific layout and use conditions. | For a promised erasure, does the selected program lose the extra representation, call or bytes named in the promise? |
| Semantic guarantees | Linear use, `replace`, `retire`, scoped conservation | Types and flow reject invalid paths. IR retains the remaining runtime obligations, effects, coordinates and ordered failures. | Does an omitted, duplicated or misbound obligation fail at the declared stage? What extra work buys the guarantee? |
| Bounded runtime work | Group scans, collections, checked byte views | Runtime and backend implement explicit bounds, ownership, storage, iteration and failure rules. | What is fixed, what varies with actual input, what is bounded and what happens at the limit? |
| Protocol composition | Recipe, ProtocolBundle, wallet and scheduling | SDK and adapter bind logical roles to concrete Cells, witnesses, groups and deployment identities. | Can the actions be realized together, with each exclusive allocation used once and each required result checked? |

Classify each promise separately. A generic helper can erase its call while
retaining a bounded scan and the checks performed by that scan. A successful
erasure says nothing about the remaining scan cost.

- Put rules requiring cross-path ownership, provenance or coverage analysis
  in the language and typed IR. A core addition must identify the missing
  invariant and show why an ordinary checked helper cannot enforce it.
- Put reusable algorithms and domain policies in ordinary libraries or
  packages. Keep fee formulas, order logic and application identifiers there.
  A function name must never grant authority or select special code generation.
- Put funding, input selection, change, physical arrangement and signing
  coordination in the builder. Any condition required of every valid spend
  needs an identified enforcement mechanism independent of a cooperative
  builder. Label a builder-only condition explicitly.
- Use an internal lowering change for redundant copies, calls, storage or
  reads. Retain the conservative form when the optimization preconditions
  cannot be established. Reject an unsupported required guarantee explicitly.

A new public construct must show at least one named authoring improvement
on a before/after example. Count independently maintained copies of a rule,
manual role or byte bindings, or invalid states an author can construct.
Moving a duplicate into a hand-maintained SDK mapping still counts. A passing
example alone is insufficient. Include an omission or mismatch and identify
where the user sees the diagnostic. Source line count is descriptive only.

## Six criteria for every proposal

| Dimension | Required evidence | Decision rule |
| --- | --- | --- |
| Semantic safety | Success and rejection cases, first observable failure, arithmetic, authority, resource disposition, aliases and effects | Reject a changed required outcome, weakened check or silently transferred obligation. |
| Authoring | Paired source and builder examples, explicit decisions, duplicated facts, diagnostics and migration impact | A new authoring feature must remove a demonstrated burden or prevent a demonstrated mistake while keeping authority and costs inspectable. |
| Execution | Exact VM cycles for successful transactions and selected groups, early and late group failures, calls, syscalls and copies where attributable | Keep per-case ceilings. Attribute material changes and report limits on attribution. |
| Space and storage | ELF and executable section bytes, frame, static call-chain bound, observed per-VM stack and memory, witness, serialized transaction and occupied capacity | Check each applicable unit and scope separately, including deployment and persistent state. |
| Composition | Role assignments, producer and consumer, physical allocations, Script groups, dependencies, conflicts and signing coverage | Resolve concrete instances. Reject conflicting allocation or missing required evidence. An unresolved schedule stays conservative. |
| Verifiability | Source occurrence, typed facts, ordered ProofPlan, lowering, independent admission, runtime results and outstanding assumptions | Each required claim needs evidence at its stated level. Keep compiler, checker, VM and node results distinguishable. |

Include host costs when the change affects compilation, checking, evidence
volume, planning or signing. Record machine, tool versions, resource limits,
input size and cache state. Use repeated controlled runs for wall time and
memory, with sample count, median and tail. Apply any declared host budget
under its pinned measurement procedure. Never promote one timing run to a
deterministic VM result.

## How a rule reaches a transaction

Reuse the [semantic foundation](CELLSCRIPT_SEMANTIC_FOUNDATION.md),
[typed IR](CELLSCRIPT_IR_CONTRACT.md) and [layout contracts](CELLSCRIPT_LAYOUT_LOWERING_CONTRACT.md).
The review is a read-only projection over their evidence. It has no power
to authorize a transaction, alter an artifact or mark a proof complete.

```mermaid
flowchart TD
    S["Source rule and selected entry"] --> T["Typed roles, obligations and effects"]
    T --> M["Checked lowering and ELF"]
    T --> B["Builder requirements and Recipe roles"]
    M --> I["Independent artifact checks"]
    I --> X["Concrete transaction and Script groups"]
    B --> X
    X --> V["VM observations and optional node evidence"]
    T --> R["Review by source rule"]
    I --> R
    B --> R
    V --> R
```

1. **Identify the subject.** Record the source closure and lock identity where
   applicable, compiler revision, toolchain, target, policy, artifact selection,
   entry kind and name, source digest, available core semantic and entry
   contract identities, interface and actual ELF digest. Keep machine, public
   interface and source identities separate. A comparison can relate two
   distinct subjects through an explicit mapping.
2. **Enumerate obligations.** Start from resolved roles, EffectFacts and
   the ordered ProofPlan. Use typed declaration and occurrence identities,
   role coordinates, field or range, relevant path, expected value or predicate,
   failure binding and effect. Distinguish multiple occurrences of one feature.
   Keep links to the source map for presentation. Names and line numbers alone
   cannot bind evidence.
3. **Locate enforcement.** For each obligation list its compile-time rule,
   emitted checks, independent checks, builder responsibilities and external
   assumptions as applicable. Preserve the original coverage status. One check
   may discharge several obligations and one obligation may require several
   checks. Preserve both directions without charging shared work twice.
4. **Attach observations.** Match the exact artifact, entry, input fixture,
   VM configuration, execution scope and outcome. For transaction evidence
   also bind the packed transaction including witnesses, resolved inputs and
   dependencies, group role and membership, deployment identity and network
   context where applicable. An edited witness invalidates the old observation.
5. **Report gaps.** Mark an unsupported relation or missing measurement with
   its reason. Reject duplicate identities, conflicting bindings, stale results,
   unsupported versions and exceeded reader budgets. Missing evidence for a
   required claim blocks that claim. Unsupported optimization analysis keeps
   the admitted conservative lowering.

The [independent checker](CELLSCRIPT_VERIFIED_ARTIFACT_BOUNDARY.md) must continue
to reconstruct its own facts. No compiler assertion, report or successful
sample proves unrestricted source-to-machine equivalence. A browser or editor
with source information alone can show declarations and requirements. It must
leave machine, execution and deployment claims unavailable.

## Comparing implementations

### Establish the control first

For each case, fix the business rule, observable failure contract, accepted
input domain, physical roles, authority, output and witness layout, compiler
policy, VM settings and measurement scope. Run both formulations on the
same success and rejection inputs. Check independent artifact admission
before attributing a saving. When multiple checks can fail, include a case
where their order affects the visible error.

Use a cost vector `C` with a value, unit, scope and evidence source for each
coordinate. Report differences only between comparable coordinates.
Positive differences mean extra cost.

| Question | Paired comparison |
| --- | --- |
| What did the stronger guarantee cost? | Explicit implementation with the new check minus the previous workload, on a compiler that can implement both. This deliberately changes semantics. Keep it out of optimization parity. |
| What did the abstraction cost? | Abstract minus explicit CellScript doing the same work on the same compiler. |
| What did the backend change? | Candidate minus baseline compiler on identical explicit source. Repeat on identical abstract source and report both deltas. |
| Did unused capability impose a cost? | Compile a pinned unrelated entry before and after the change. Also add an unreachable private use beside the selected entry and compare executable dependencies, frames and runtime work. |

An explicit control must enforce the same guarantees, including validity
of inactive result fields where observable. Rust controls can supplement
these comparisons. Compare distinct public return types as design options
under a matched caller contract. Such a comparison cannot authorize an ABI
substitution. Diagnostic pass suppression can help locate a cause. The normal
[compilation policy](CELLSCRIPT_COMPILATION_POLICY.md) remains the reference.

Use identical packed bytes and resolved inputs where possible. If deployment
identity must change, record both identities, the permitted differences and
a mapping of equivalent roles, inputs and checks. Label an isolated synthetic
comparison separately. Rebuild dependent bundles and signing inputs before
making a deployment claim. Compare first failure within the same ordered
entry. If different Script hashes change group order, report the transaction
diagnostic separately and replay each corresponding group.

### Decide without a weighted score

1. **Check semantics.** A violated guarantee, incorrect observable failure,
   changed public contract outside a versioned migration or failed independent
   check blocks the change, regardless of measured savings.
2. **Check coverage and budgets.** Enumerate required cases and metrics before
   running the candidate. A missing required row, unknown required bound or
   exceeded ceiling fails. Keep existing exact wire-size constraints, absolute
   ceilings and matched Rust limits. Never regenerate a ceiling from the
   candidate under test.
3. **Compare all applicable paths.** Equal coordinates mean parity within the
   stated scope. For automatic optimization prefer a candidate with no
   regression and at least one strict improvement. Keep the existing lowering
   on ties. Mixed results are a trade-off. A missing comparable control leaves
   the comparison undecided. A cheaper success cannot offset an out-of-budget
   rejection.
4. **Record the decision.** For a trade-off keep the current default until
   the owning issue records the exact workloads, per-path deltas, benefit,
   applicable limits, alternatives and explicit acceptance under the existing
   project policy. Any proposed budget change gets a separate justification
   and review. New guarantees require a named benefit and their own budget.
   Removing required checks is never an optimization option.

A claim of *identical ELF* requires direct byte comparison. *Erased call*
requires evidence from the retained call graph and machine output.
*No measured overhead* requires every claimed resource to be no worse for
every named input. *Bounded cost* must name the bound, assumptions and
derivation. A measured sample maximum supports a regression ceiling only.
Publish the narrowest claim the evidence supports.

### Accounting rules

- Keep entry estimates, selected [Script group](https://docs.nervos.org/docs/tech-explanation/script-group-exe)
  measurements and transaction totals separate. Include child work once.
  Independently replayed groups after a rejection may include work the
  transaction verifier never reached. Leave an unavailable total absent.
- Keep executable section size, full deployed ELF size and off-chain evidence
  bytes separate. Report the largest frame, static call-chain bound, observed
  stack and touched memory per VM. Static load and store counts describe code.
- Report code Cell and live state [occupied capacity](https://docs.nervos.org/docs/tech-explanation/capacity)
  in shannons from the concrete layout. Include input and output totals and
  the net change when both sides are available. Witness bytes are part of
  serialized transaction bytes. List actual fees separately if observed.
  Follow the [builder contract](CELLSCRIPT_CAPACITY_AND_BUILDER_CONTRACT.md).
- Express growth using independent variables such as declared maximum `N`,
  actual count `n`, encoded width, selected tag position and failure position.
  Separate fixed setup, repeated work and termination. Derive bounds with
  checked arithmetic. An unsupported loop, unknown external cost or overflow
  leaves the affected bound unknown. A fitted slope stays an estimate.
- A source-only [schedule](CELLSCRIPT_SCHEDULER_HINTS.md) leaves conflicts
  unresolved. For concrete schedules include funding, change, dependencies
  and declared application aliases. A successful one-step assignment says
  nothing about future exit availability.

## What the first implementation should explain

The following are **local observations for reproduction**, taken on
[`bfaddfe2`](https://github.com/CellScript-Labs/CellScript/commit/bfaddfe2a1e696ebca5a1a021dd8d658ff23d7c2)
with pre-existing working-tree changes. The reports recorded
`source_dirty = true`. The compiler was 0.40.0-beta.1, Edition 2027
authoring-v18, Rust 1.97.1 and `cellscript-unified-v1`. The cost corpus
used ckb-testtool 1.1.1, ckb-script 1.1.0 and ckb-vm 0.24.14.
Reproduce on a clean pinned candidate before adopting any new ceiling.
Earlier results on other revisions keep their original scope.

**Erasure.** The rollover relation and explicit control produced identical
2,224 B ELFs. The exact-recipient transfer relation produced 2,648 B
and its explicit control produced 2,672 B. Both pairs passed independent
artifact checks. The [paired assertion](../tests/authoring_replace.rs)
currently compares sorted ProofPlan feature names after basic validation.
The transfer pair demonstrates why byte equality needs its own assertion.

**Representation.** The [linked 17-byte result](../tests/zero_cost_abstractions/sum_results.rs)
keeps one return live across a second call. Both columns of cycles describe
successful transactions. Empty and populated refer to the first return.

| Form | Empty cycles | Populated cycles | ELF bytes | Observed peak stack bytes |
| --- | ---: | ---: | ---: | ---: |
| Flag and fixed bytes | 5,258 | 5,486 | 2,384 | 5,776 |
| Direct enum | 4,424 | 4,818 | 2,480 | 5,792 |
| Enum inside a record | 5,823 | 6,220 | 2,480 | 5,952 |

The direct enum saved 834 and 668 cycles at the cost of 96 ELF bytes and
16 peak stack bytes. The wrapper deserves a trace before any decision
about copying or storage. The [historical retirement comparison](reports/0.40/RETIREMENT_COSTS.md)
illustrates a different question. An added absence proof cost 1,234 cycles
on one fixture. A compiler change saved 189 cycles with that same proof.

**Scale.** The [bounded input fixture](../tests/fixtures/bounded_group_input.cell)
varied both `N` and `n` in the [growth sweep](../tests/support/cost_growth.rs).
All three ELFs were 1,528 B. Their digests were matched individually to
the execution records. Late rejection means a zero amount in the last Cell.

| N = n | Action estimate | Successful Type group cycles | Successful transaction cycles | Late rejection group cycles | Transaction bytes |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 132 | 3,657 | 4,239 | 3,072 | 198 |
| 4 | 132 | 10,485 | 11,067 | 9,900 | 354 |
| 16 | 132 | 37,797 | 38,379 | 37,212 | 978 |

The [IR estimate](../src/ir/cell_patterns.rs) counts instructions, branches
and Cell operations. [Scheduler hints](../src/ir/entries.rs) can raise it.
The [profile projection](../src/cli/commands/analysis_reports.rs) repeats
the entry estimate on proof rows. Summing those rows would count the
same hint repeatedly. The access records already distinguish the three
bounds. Show the scan domain and the extra probe at the boundary even
when no cycle upper bound is available.

**Composition.** The [four-artifact fixture](../tests/business_corpus.rs)
ran five groups. Its successful transaction used 39,512 cycles and 1,423 B,
including 321 witness bytes. The output Cells occupied 32,800,000,000
shannons. The five rejected variants had group observations and unavailable
transaction totals. These are local VM and builder observations.

## Proposed review output

Start with an opt-in, versioned, off-chain report produced from existing
native evidence. Keep the current `cellc profile` JSON and scheduler plan
compatible. Coordinate the native projection with
[#192](https://github.com/CellScript-Labs/CellScript/issues/192).
The same data should answer an author's question at the source location
and a maintainer's question about a regression.

| Record | Minimum content |
| --- | --- |
| Subject | Version, identities and configuration from the evidence rules above, assurance mode, fixture and comparison mapping when present |
| Obligation | Typed occurrence, source location, paths, role, expected behavior, enforcement sites, evidence references, remaining assumptions |
| Observation | Unique observation ID, metric, unit, scope, path, input dimensions, evidence kind, value or reason, referenced subject |
| Decision | Explicit control, promised property, required metrics and limits, per-case differences, verdict, owner and outstanding work |

Keep evidence kinds distinct. An estimate describes a heuristic. A static
bound needs its derivation. A measurement needs a matching run. A configured
limit belongs to the decision. Unavailable values carry a reason. Shared
observations have one ID referenced by all relevant rules.

Illustrative excerpt for the last successful scan above, with subject
identities omitted for readability. This is a proposed display.

```text
verify    BoundedCellSet<Token, 16>    GroupInput
  Declared maximum                 16 Cells
  Logical data probes              at most 17 including termination or excess
  Action estimate                  132 cycles, IR heuristic
  Type group observed              37,797 cycles, n = 16, success
  Transaction observed             38,379 cycles, n = 16, success
  Cycle upper bound                unavailable, no validated derivation
```

The logical probe count follows the [bounded scan contract](CELLSCRIPT_BOUNDED_GROUP_INPUT_CONTRACT.md).
It covers attempts to obtain the next element. Other field reads, instruction
counts and cycles have their own scopes.

## Implementation plan and acceptance

The first delivery covers four examples end to end. Each step produces a
reviewable change and its own evidence. Start with steps 1 and 2. Steps 3
and 4 can then proceed independently. Step 5 consumes both. Step 6 qualifies
the combined result. The checkboxes record branch evidence for each step.

### 1. Freeze the comparison cases

**Owner — compiler test and cost tooling maintainers.** Add a versioned fixture
inventory beside the [existing cost corpus](../tests/cost_corpus.rs). Record
the four subjects, explicit forms, required claims, fixture IDs, expected
outcomes, applicable budgets, evidence sources and exclusions. Use the
[existing provenance capture](../tests/support/cost_provenance.rs) and
[cost validator](../crates/cellscript-tools/src/cost_evidence.rs). Preserve the
v3 report contract. Put new experimental measurements in a companion report.

- [x] Reproduce erasure, representation, scale and composition on a clean
  pinned revision twice. Require exact repeatability for deterministic metrics
  on fixed inputs. Explain every difference from the local observations.
- [x] Revalidate all 3 matched, 18 growth, 41 expanded and 9 scalar rows and
  all 6 multi-Script cases. Keep the existing execution inventory and frozen
  limits. Record input and output digests for the new samples.
- [x] Demonstrate rejection of a missing case, a duplicate case, a stale
  digest, a mismatched VM configuration and a required unavailable measurement.
  An actual rejected transaction retains its unavailable total.

### 2. Make the semantic promises testable

**Owner — frontend, IR and artifact checker maintainers.** Split the
[successor tests](../tests/authoring_replace.rs) into obligation checks,
byte checks and paired VM execution. Add explicit role and failure
expectations independent of the compiler's reported feature names. Map
bindings by role and typed operands across the two formulations.

- [x] Require identical ELF for the pinned rollover pair and the eligible
  [settlement helper](../tests/zero_cost_abstractions/semantics.rs). Check
  erased calls separately. Test rollover 7 → 8, 7 → 7 and 7 → 9 on both forms.
- [x] Run both transfer forms with the amount preserved and the requested
  recipient, then test zero input amount, changed output amount, wrong
  recipient and combined failures. Verify the declared order
  and exit codes within each entry. Record any semantic mismatch before
  drawing a cost conclusion. Byte identity is optional for this pair.
- [x] Show a missing envelope treatment and a double disposition rejected at
  source. Change a field binding while preserving the feature names and
  require the relevant check to fail. Cover an unchanged schema and a new
  implicit field in the upgrade review.
- [x] Compare flat, direct and wrapped results at 17, 33 and 66 bytes,
  including empty and populated results, wrong expectations and two live
  returns. Include the real quote case distinguishing valid zero from
  rejection. Check canonical observable bytes and retained-call storage.
  Record both standard and diagnostic runs separately.

### 3. Explain scale and remaining work

**Owner — runtime, compiler tools and CLI maintainers.** Use the
[bounded input runtime tests](../tests/authoring_parity.rs), access provenance
and [measurement helpers](../tests/support/cost_measurement.rs). Build the
read-only report first. Share its typed projection with native editor
consumers. Coordinate the general cost model and optimization remarks with
[#192](https://github.com/CellScript-Labs/CellScript/issues/192).
Keep the existing hint available for current consumers.

- [x] Fix one ELF with `N = 16`. Execute `n = 1, 4, 16` successes, zero
  amount at the first and last positions, a malformed final element and
  `n = 17`. Cover zero inputs separately with an output invoking the Type
  group. Also fix `n = 1` and vary `N = 1, 4, 16` to isolate bound changes.
- [x] Report setup, repeated reads, termination or excess detection, actual
  count and failure position where observed. Show which values remain unknown.
  Verify that an estimate cannot satisfy a measured budget, a sample cannot
  satisfy a proven bound and shared observations contribute once.
- [x] For the existing 32-byte policy sweep check 1, 2, 4 and 8 actions,
  first and last selections and late rejection. Keep the single-record
  witness at 137 B. Preserve the group-bound-16 growth limits of 1,856 ELF
  bytes, 41,100 successful transaction cycles, 5,376 maximum frame bytes
  and zero witness bytes under the [frozen fixture](../tests/fixtures/cost_corpus/growth_budgets.json).
  These limits apply only to that original row.
- [x] Requesting the report must leave the ELF, metadata, lowering record,
  source map, build identity and existing machine-readable outputs unchanged.
  Test cold and warm builds, both assurance modes, absent observations and
  a stale witness. Editor-only analysis must display the limits of its evidence.

### 4. Test the full transaction

**Owner — SDK, CKB adapter and application maintainers.** Use the existing
[order Recipe](../examples/ckb-sdk-builder/examples/finance_node/order_recipe.rs),
[paired ledger](../crates/cellscript-tools/src/finance_assurance/solvency/ordinary_recipe.rs)
and [role analysis](CELLSCRIPT_ROLE_ANALYSIS.md). Compare one partial fill
with the ordinary builder. Keep the non-financial rollover as a control.

- [x] Bind order state, escrow, maker payment, purchased asset, change and
  signing roles. Trace each required outcome to a checked group or a named
  external assumption. Count manual bindings in both builders. List any
  duplicated facts the Recipe still requires.
- [x] With identical funding, dependencies, signer inputs and deterministic
  signing, require matching packed transaction bytes and group membership.
  Record output capacity, witness size, group and transaction cycles, and
  planner work separately. Cross-check the declared amounts against the
  independently reconstructed ledger.
- [x] Test a missing payout, wrong recipient, insufficient payment, overlapping
  exclusive allocations, an under-capacity output, a stale signing input and
  a competing cancellation. Name the rejecting layer for each. Shared reads
  must remain legal. Show a disjoint pair and an unresolved scheduling case.
- [x] Reconcile the four-artifact case and five rejection variants. For
  successful execution verify the five-group total. Preserve independent
  group observations on rejection without inventing a transaction total.
  Keep local VM, signed builder and node receipts separate.

### 5. Exercise the decision on a real change

**Owner — backend and cost tooling maintainers.** Trace the wrapped result
through the actual call layout, retained buffers, copy sites and frame
lifetimes. Compare one bounded candidate or document why the current
lowering is required. Use [execution attribution](../tests/cost_attribution.rs)
as a model, extending its scope explicitly before attributing new fixtures.

- [x] Publish explicit and abstract forms on both revisions, a non-user
  control and per-path deltas. Retain the original form when evidence is
  incomplete. A documented decision to keep the current form is a valid
  experimental result.
- [x] Exercise parity, strict improvement, mixed trade-off, regression,
  missing evidence and changed semantics in the comparison tests. A faster
  candidate that drops a required check must fail. A comparison with new
  proof work must show the cost of the new guarantee separately.
- [x] If changing lowering, preserve observable encoding, ownership, aliases,
  order of failures, effects and checked ABI. Add independent checker
  regressions for any changed machine contract. Compare unrelated entries
  and generated builders and account for every changed executable identity.

### 6. Qualify and publish the decision

**Owner — compiler, developer tooling and gate maintainers.** Publish the
fixture inventory, versioned report description, positive and negative
examples, acceptance results and remaining gaps. Link new native behavior
from the gate policy and the relevant CLI, editor and builder tutorials.
Keep routine reports under `target/`.

- [x] Run the applicable [project gates](CELLSCRIPT_GATE_POLICY.md) on one
  clean candidate. The ordinary `commit` gate and focused checks cover each
  change. Use `dev` for integration, `backend` for backend integration and
  `ci` before claiming merge readiness. Record actual exits and report
  identities. Production and deployment claims require their existing
  release and network evidence.
- [x] In CI validate fresh reports after their owning suites. Fail on missing
  required cases, unknown schema versions, incompatible subjects or budgets,
  and silent loss of negative coverage. Keep CLI tests serial. Verify the
  report path works without a new runtime, node or solver dependency for
  ordinary compilation.
- [x] Publish a disposition for each promised property, including every
  accepted trade-off, known unsupported case and follow-up owner. The first
  delivery is complete when all six steps have evidence. Accepting the RFC
  alone records the design decision.

## Compatibility, rollout and rollback

Ship the fixture changes first, then a report opt-in, then consumer views.
Enable new gate checks only after positive and negative fixtures pass and
the required cases have stable identities. Keep existing checks active
throughout. Pin any added report schema independently. Specify reader
budgets for bytes, record count and references before accepting external
reports. Bound traversal and reject dangling or cyclic references where a
DAG is required.

The initial projection must leave [source semantics](CELLSCRIPT_SOURCE_CONTRACT.md),
the witness ABI, public layouts, scheduler decisions and the four-file
artifact bundle intact. Both assurance modes retain the same code generation
for the same resolved policy. The metadata-only browser stays within its
existing scope and size budget. Any future public setting or incompatible
record change needs its own versioning, producer and reader migration,
cache invalidation and deployment review.

If the projection fails, disable the new presentation path and keep existing
verification and budgets. Block any claim that depends on the missing
evidence. If a lowering candidate regresses, retain or restore the accepted
lowering and revalidate rebuilt artifacts. Never reuse old deployment or
signing evidence for changed identities.

## Related work and ownership

This RFC owns the criteria for adding an abstraction and the first four
cross-layer examples. The following tracks retain their existing decisions.

| Track | Boundary |
| --- | --- |
| [#192](https://github.com/CellScript-Labs/CellScript/issues/192) | Compiler optimization policy, cost model, observability and any public tuning decision. This RFC specifies what the examples must be able to explain. |
| [#116](https://github.com/CellScript-Labs/CellScript/issues/116) and [#117](https://github.com/CellScript-Labs/CellScript/issues/117) | General backend costs and abstraction-specific residuals respectively. Route implementation to the owner identified by the paired comparison. |
| [#193](https://github.com/CellScript-Labs/CellScript/issues/193) | Formal refinement and optimization proofs. Report the actual level of verification available today. |
| [#110](https://github.com/CellScript-Labs/CellScript/issues/110), [#182](https://github.com/CellScript-Labs/CellScript/issues/182) and [#189](https://github.com/CellScript-Labs/CellScript/issues/189) | Conditional feasibility, financial composition and comparative economics. The partial fill exercises a general mechanism without requiring the full product roadmap. |

The proposed default is to retain one deterministic compiler strategy,
require case-specific evidence for every erasure claim and expose the
remaining obligations before considering any new author controls.
