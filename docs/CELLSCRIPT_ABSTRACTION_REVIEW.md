# Reviewing an abstraction on 0.42

[Strategy RFC](CELLSCRIPT_ABSTRACTION_STRATEGY_RFC.md) · [Policy investigation](https://github.com/CellScript-Labs/CellScript/issues/192) · [Implementation](https://github.com/CellScript-Labs/CellScript/issues/195)

The default remains `cellscript-unified-v1`. Use a precise type when it
expresses the actual rule. Start by naming what must survive lowering and
what is expected to disappear. Keep an explicit control with the same
obligations. A retained call, a shorter ELF and a smaller observed stack
are three independent questions.

See the [acceptance record](reports/0.42/ABSTRACTION_ACCEPTANCE.md)
for the qualified revision and the [measurements](reports/0.42/ABSTRACTION_MEASUREMENTS.md)
for exact costs on successful and rejected paths. The
[follow-up acceptance](reports/0.42/PROFILE_SELECTION_ACCEPTANCE.md) covers
live profiling, growth analysis, automatic choices and node replay.

## Inspect one entry

Run these commands from the repository root with the native compiler.

```sh
cellc profile tests/fixtures/bounded_group_input.cell --entry verify --abstractions
cellc profile tests/fixtures/bounded_group_input.cell --entry verify --abstractions --json
cellc profile tests/fixtures/bounded_group_input.cell --abstractions --artifact-assurance compiled --json
```

For this file the resolved limit is three Cells and four logical probes
including termination or excess detection. The entry estimate of 132 cycles
is an IR heuristic. Repeating that number for each check would double count
one estimate. These three invocations do not execute the program. An
unknown entry is an error. Use `--measure` to run the local verifier.

### Native review v1

`cellscript-abstraction-review-v1` is a read-only view. It has no admission,
cache-selection, signing or code-generation authority. Existing profile
JSON, scheduler witnesses, the compiler policy, ABI and browser summary
keep their own versions.

| Field | Interpretation |
| --- | --- |
| `subject` | Source units and hashes, package lock hash when present, compiler, edition, compatibility, target, policy, assurance, typed semantics, public interface, checked entry contract when available, artifact hash, SHA-256 and bytes. |
| `entries` | Match on kind and resolved ID. Follow ordered obligation IDs to origins, scopes, effective reads, checked obligations, coverage and builder assumptions. Resolve named operands through the locals and typed blocks, including failure edges. Compare roles and their actual coordinates across forms. |
| `machine` | Native independent lowering. Join proof IDs to records and to mapped intervals. A range can serve several obligations. Use each physical range once. Coverage retains the source map's limitations. Compiled assurance leaves this field null. |
| `calls` and `call_changes` | Local block and operation coordinates, resolved target, contract, parameters and return type. Multiplicity changes compare the same caller in an internal run with inlining disabled. Missing, moved or duplicated sites do not establish one-to-one source equivalence. |
| `inlining_estimates` | Per control site, the copy estimate is the reachable body in 4-byte words minus one call word. It assumes the shared definition remains. Branch sites, caller recurrence, callee depth, storage, outgoing stack and same-block live locals explain why this can overstate or understate actual cost. |
| `comparison` | Actual change in the whole artifact's text length relative to the control. It includes downstream layout effects. Arithmetic and attribution at each site remain separate. |
| `static_stack` | Single-VM call-chain bound derived from independently decoded ELF control flow, or a reason it is unknown. |
| `observations` | `unavailable`, `supplied` or `measured`. The last state requires a fresh local run with matching group replay. Supplied rows retain their external provenance. |
| `growth` | Per-series sizes, adjacent intervals and exact rates for comparable points. |
| `optimization` | Actual compiler decisions and, when a selected rewrite is measured, a paired run with just resource selection disabled. |
| `deployment` | No assertion of deployment or of available live capacity. Deployment requires independent evidence of the actual network and Cells. |

The analysis spends at most 65,536 traversal units on the bounded graph
queries and follows at most 64 local calls per chain. Dynamic frequency,
physical register pressure, eliminated materialization and an unsupported
bound remain unknown. The same-block proxy only counts earlier definitions
used later in that block. It cannot predict spills across a join. A missing
diagnostic control leaves the selected build untouched. Native LSP hovers
use the source projection and explicitly identify unmeasured costs.

### Measure one entry

The default native CLI includes the `profile-vm` feature. These examples
run locally, without a node, network access to a chain or an existing
observations file. They imply `--abstractions` and require independent ELF
evidence. Use a qualified `--entry action:NAME` or `--entry lock:NAME` to
select a specific executable from a larger module.

```sh
cellc profile tests/fixtures/bounded_group_input.cell --measure --entry verify
cellc profile tests/fixtures/bounded_group_input.cell --fixtures tests/fixtures/profile_group_inputs.json --json
cellc profile tests/fixtures/profile_resource_selection.cell --sweep x=0,1,2,4,16,17,33,18446744073709551615 --json
cellc profile tests/fixtures/profile_shared_leaf.cell --sweep x=0,1,18446744073709551615 --json
cellc profile tests/fixtures/capability_anchor_authorization.cell --entry lock:authorize --sweep credential=1,42,43
```

- `--measure` derives inputs from the entry ABI. A single bounded group
  scan exercises the empty set, powers of two, the full set, one excess
  input, a zero first or last element and a truncated last element. A
  funding input and a selected output activate the empty Type group.
  Generated records use simple nonzero field values. Their suitability
  for a business rule must be checked against the reported verdict.
  The automatic scan limit is 255 elements and 64 KiB including excess.
- Other entries get one selected input and a witness encoded by the
  production ABI. Scalar defaults are one. Variable schema arguments
  exercise lengths 1, 4, 16 and 64. With no scale to vary, a single case
  reports insufficient samples. `--sweep` varies one named unsigned
  witness parameter over 2 to 32 distinct values in its type's range.
- `--fixtures` takes a [versioned input file](../tests/fixtures/profile_group_inputs.json).
  Supply an exact entry, unique case names, series and an axis chosen
  from `group_inputs`, `group_outputs`, `input_bytes`, `output_bytes`,
  `script_args_bytes` and `witness_bytes`. Sizes come from the constructed
  inputs. Each cell has hex `data`, optional `capacity` in shannons
  (default 100,000,000,000) and optional `group` (default true). Use
  `group: false` for funding inputs or unselected outputs. Only inputs
  belong to Lock groups. Optional `script_args` and `witnesses` contain
  exact hex bytes, including any Molecule envelope. An `expected_exit`
  mismatch fails the command. A file may contain at most 1 MiB and 32
  cases, each with 1 to 256 total cells, at least one input and at most
  256 witnesses. Measurement fields in a fixture are rejected.

The runner deploys the stripped ELF and a pinned testtool always-success
lock into a deterministic local context. It records the normalized input
inventory hash, packed transaction and resolved Cell digests, group
indices, Script hash, program digest, VM version and ISA. The auxiliary
lock differs from the compiled lock in the historical corpus. Compare
group costs across those harnesses and keep their transaction totals
separate. The transaction verifier runs with a 10,000,000 cycle limit.
The ordinary group scheduler and instruction replay must agree on cycles
and exit. Setup failures, traps, budget exhaustion, absent groups and
multiple VM generations cannot produce a successful report. This runner
supports one profiled Type or Lock group with local cells and code
dependencies. Use the dedicated harnesses for headers, extra dependency
programs, child VMs, multiple coordinated groups and node evidence.

Sum the exclusive owner buckets in `execution` and the scheduler/loading
remainder once. Guest pages include ELF, argv and VM buffers. Peak stack
uses the post-argv entry SP. A rejection has an observed group cost and
a null transaction total. No run supplies a static cycle upper bound.
The profile leaves build products, locks and the incremental cache alone
when measuring. A change in deployed program identity can change a script
hash or transaction even when the fixture inputs are identical.

### Read the growth series

Group by entry, series, size axis, exit, probe outcome, failure position,
VM version and ISA. Live rejections additionally distinguish the set of
executed PCs. Keep independent workloads in separate series. A PC set
does not distinguish every path ordering. Imported v1 observations have
a comparable axis only for recognized bounded scans. Their status stays
`supplied`. Never mix the two sources in a sweep.

Each metric has its own adjacent signed differences. With at least three
distinct sizes, equal reduced rational slopes give `linear` or `constant`.
Otherwise the report distinguishes nonlinear nondecreasing, nonlinear
nonincreasing and non-monotonic samples. Two samples give one interval.
Duplicate sizes give `ambiguous-size`. Missing coordinates stay unavailable.
Differences below the JSON signed integer range use exact decimal strings.
For the scan fixture, group cycles are 1,381 at zero inputs and increase by
2,276 for each additional successful input in the measured range. This
describes those observations only.

### Inspect compiler choices

The [compilation policy](CELLSCRIPT_COMPILATION_POLICY.md#automatic-resource-selection)
describes the legal alternatives and budgets. Site costs are conservative
machine models. Inspect the recorded plan and its four deltas in the
declared order. The detail cap is 1,024 sites. Counts include omitted sites.
For a selected change, `optimization.replay` reports the isolated control,
its independently verified identity, the selected identity and measured
differences on every case. The full contract hash includes private
operations and may change when a helper disappears. Each side must retain
the same entry contract fields, parameter and return ABI, Cell bindings,
effects, obligations, public interface and source. Counters are compared
per path, including each syscall number. Unknown stack bounds prevent a
dominance verdict. Failure transaction totals remain outside the comparison.
Fixture results never feed back into an ordinary compilation.

### Attach a local observation

The runner owns the artificial transaction and resolves the code and input
Cells. This example supplies its own isolated file so the closure matches
the one used in the fixture. Keep `target/review-input` free of other
`.cell` files. An additional source can change the source closure hash
even when the selected ELF is identical.

```sh
mkdir -p target/review-input
sed 's/BoundedCellSet<Token, 3>/BoundedCellSet<Token, 16>/' \
  tests/fixtures/bounded_group_input.cell > target/review-input/scan.cell
cargo test --locked -p cellscript --test abstraction_review
cellc profile target/review-input/scan.cell --entry verify --abstractions \
  --observations target/cellscript-cost/abstractions/scans.json --json
```

A matching report selects eight rows for this subject. For `scan/16/full`,
inspect the 16 concrete input coordinates, 17 probes
and the final absent element. Probe offsets start at the first guest
instruction. Intervals between starts include the prior syscall and the
body up to the next probe. Setup, intervals and the final segment together
account for guest work. Loading and scheduler overhead occupy a separate
bucket. An early failure reports the last observed index. A failure after
termination cannot identify a failing element. A scan row references the
same observation as the raw trace.

Pointing that command at the original bound-three file must fail. Editing a
witness changes the packed transaction digest. Reusing its old observation
is invalid even when the raw transaction hash is unchanged. A compiled-only
artifact cannot satisfy this independent match.

### Companion files and gate ownership

The [v1 inventory](../tests/fixtures/cost_corpus/abstractions.json) freezes
five families. Rollover covers 6 rows and transfer covers 12. The scan sweep
has 10 rows. Three widths, three forms, two configurations and four paths
give 72 result rows. Two quote forms, two configurations and nine paths
give 36 more. Diagnostic pass isolation is internal to the tests.
The signed order and multi-Script fixtures have their own evidence paths.

Each `cellscript-abstraction-samples-v1` file is limited to 4 MiB, 256
observations and 128 observed result transfers per row. It contains the
source commit, dirty state, tracked and untracked digests, toolchain, lock
and inventory digests, VM configuration and observations. The producer
hashes the ordered tuple in [SampleSet::digest](../src/abstraction_review/observations.rs)
with SHA-256. Each inventory subject digest covers the ordered array of
case, source, entry, policy, ELF, typed semantics, interface, entry contract,
serialized transaction, resolved Cells and exit. Review changes to these
fixtures separately from changes to limits. A checksum identifies content.
It cannot authenticate an arbitrary producer.

Each row keeps the measured Script group including child charges in its
own scope. The five families require one guest VM. Rejected transactions
have a null total. Executed instruction counts include the VM's decoded
instruction forms. Exclusive PC buckets and the scheduler/loading remainder
must reconcile to the authoritative group measurement. Copy-site counts
are a view into those buckets. The shared memory-copy routine has a
separate bucket. The inspector reads return slots without charging extra
guest pages. Static call-chain bounds, peak observed stack and touched
guest page bytes differ in meaning. Capacity is in shannons. The code
Cell uses the test deployment's actual output and data length. Serialized
transaction size uses the in-block convention for the comparative corpus.
The signed builder reports packed length separately. Witness payload bytes
are already within those sizes.

The existing v3 validator runs first. The additional validator rejects an
unknown schema, mismatched setup, missing or duplicate required path, stale
subject, absent required stack bound, substituted exit, altered return
storage, or changed budget mapping. A failed full run leaves invalidation
markers or a failing gate. Use fresh output paths when comparing candidates.

`cellscript-abstraction-decisions-v1` reports fourteen comparisons of the
linked and quote families. Each path carries the paired IDs, actual exit,
coordinate differences and availability of the transaction total. Only
the deployed code dependency and the Type code hash may be rebound for
the matched callers. Keep the original transaction and both deployments
available for inspection. Distinct public return types remain distinct
contracts. No verdict permits silent substitution.

### Decision rule

Reject a weaker check, a changed required outcome, an invalid machine
contract or a failed independent check. A new guarantee needs a named
benefit, a separately priced control and its own budget. Reject an exceeded
ceiling, leave missing evidence undecided and keep a tie unchanged. A
strict improvement must be no worse on every required coordinate for every
path and better on at least one. A regression cannot be canceled by another
case. Mixed trade-offs retain the current implementation pending review.
The [comparison tests](../crates/cellscript-tools/src/abstraction_evidence/comparison.rs)
exercise these cases. Only measurements can satisfy measured ceilings.
A maximum over a finite sweep cannot satisfy a required proof.

The [ordinary order builder](../examples/ckb-sdk-builder/examples/finance_node/order.rs)
and its [Recipe](../examples/ckb-sdk-builder/examples/finance_node/order_recipe.rs)
share the signing and deployment inputs. See the
[disposable node workflow](../examples/ckb-sdk-builder/README.md#disposable-financial-node-example).
The signed partial fill has a separate `cellscript-partial-fill-review-v1`
record. It includes the group replay of exactly those packed bytes, the
planner's work, and isolated mutations. The node RPC only supplies the
aggregate. Use the [signed ledger](../crates/cellscript-tools/src/finance_assurance/solvency/ordinary_recipe.rs)
to check the actual credits, capacity, signing group and remaining escrow.
