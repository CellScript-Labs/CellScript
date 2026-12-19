# Tutorial 14: Verified Artifacts and Executable Tests

CellScript 0.24 added two related boundaries: a standalone checker for generated
CKB ELF bundles, and package scenarios that must name and run an execution
backend. Together they make more compiler claims independently inspectable
without calling local execution chain evidence.

The current four-file bundle carries `cellscript-typed-semantics-v19` inside
lowering record v16 and semantic source mapping in source-map v4. The checker
independently validates the IR-shaped typed record, recomputes its layout,
identity, operation, dataflow, ownership, and borrow invariants, and checks its
connection to entry ABI and final machine blocks; failures use stable `V2419`
and `V2420` codes. It does not reconstruct the record from source and still keeps
`semantic_equivalence_claimed = false`.

The typed record requires explicit value-ability declarations. The checker
independently checks their
field support; interface inspection checks constraints for present public
generic instances. These checks do not establish universal template admission
or an open-participant compatibility receipt.

Lowering record v12 gives the five typed HeaderDep scalar reads field-specific
machine contracts. The checker decodes their CKB syscall number, selector or
RawHeader offset, exact 8/208-byte length checks, and terminal error paths; a
metadata or instruction mutation cannot retain the checked bundle merely by
recomputing its outer hashes.

The same version gives `script::hash` a fixed machine contract. It checks the
canonical 53-byte Molecule prefix, up to 459 args bytes, the four CKB hash
types, byte copies into a 512-byte preimage buffer, the bounded CKB Blake2b
target, and invalid-construction error 72.

Typed semantics v16 embeds `cellscript-semantic-foundation-v8`. The independent
checker validates its hash-consed provenance DAG, artifact entry-selection
contract, transaction roles, exhaustive Cell dispositions, claim enforcement
classes, executable-claim links to the condition provenance node, ordered typed
success/failure branch, and fail-closed runtime error, plus operation
nodes and layered semantic IDs. `CoreSemanticId` uses the
`cellscript-core-semantic-id-v3` projection of each typed entry and helper's
parameters, Cell bindings, value definitions, operations, control flow and
obligations. Computed successor fields and Lock targets therefore affect the ID
even when they reuse the same local number. `SourceDigest` and source-span
mappings remain separate; formatting spans do not enter this projection.
Equal IDs alone do not prove machine equivalence or transaction acceptance.

The explicit Type-policy dispatch record also binds variant tags, resource
layout, fixed group roles, ordered common checks and the outer witness ABI.
Independent projection checks and direct VM execution are separate evidence;
the current checker also decodes the bounded witness scanner,
selector, common-check dominance, tag branches, argument forwarding and exact
action adapters. Action predicate meaning and deployment authentication remain
separate evidence.

## Build the Four-File Bundle

The checked-in `scenario_basics` package is the smallest complete example. From
the repository root:

```bash
cd examples/scenario_basics
cellc build --frozen --offline --json
```

The build emits:

```text
build/main.elf
build/main.elf.meta.json
build/main.elf.lowering.json
build/main.elf.sourcemap.json
```

The lowering record is a canonical, versioned boundary over typed types,
locals, operations, calls, effects, ownership and borrows; entries, basic
blocks, CFG and call edges; ABI and stack declarations; ProofPlan links,
syscalls, runtime-error exits, and final machine ranges. The source map connects
source spans and lowering blocks to those final instruction ranges. All four
files bind the same source, resolved compatibility profile, semantic layers,
and artifact.

Entry-wide ProofPlan obligations appear on the owning lowering entry. Block
and source-map links describe obligations localized to those ranges. Scenario
coverage can use the entry's ProofPlan links when a mapped range has none.

Inspect the semantic projection directly:

```bash
cellc expand .
cellc --json expand .
```

The first command is a deterministic human review view. The second emits the
canonical semantic-foundation JSON. Neither command claims source-to-machine
semantic equivalence.

An Edition 2027 Type group artifact selects an `action` and records the role
bindings, coverage, layout and dispatch separately from its execution context.
An explicitly selected ordinary `lock` records a `lock-group` authorization entry. The independent
checker validates both entry contracts and
recomputes their hashes. See the
[`CellScript authoring grammar`](../CELLSCRIPT_AUTHORING_GRAMMAR.md) for the
bounded source and lowering contract.

Assembly output does not emit or claim this boundary.

## Run the Independent Checker

Verify the default bundle:

```bash
cellc verify-artifact build/main.elf --json
```

For non-default paths:

```bash
cellc verify-artifact build/main.elf \
  --metadata evidence/main.meta.json \
  --lowering-record evidence/main.lowering.json \
  --source-map evidence/main.sourcemap.json \
  --json
```

The standalone checker validates bounded schema, identity, CFG, ABI, frame,
stack, ProofPlan, ELF, RV64 instruction, branch/call, syscall, block-digest,
and source-map invariants. It does not load the CellScript front end or code
generator. Keep these report fields distinct:

- `binding_verification`: the bundle identities agree;
- `structural_verification`: the independent structural policy passed;
- `lowering_record_verification`: the lowering contract passed;
- `ckb_vm_evidence`: whether CKB-VM was actually executed;
- `chain_evidence`: whether separate chain evidence was supplied; and
- `semantic_equivalence_claimed`: remains `false` for this boundary.

A successful checker result is not proof that arbitrary source is equivalent
to arbitrary RISC-V. It is also not RPC admission, deployment, commitment, or
confirmation evidence.

Its budgets are explicit, among them a fixed-width type spelling of at most 32
nested brackets and 4096 items. An entry that needs the explicit parameter
ABI is lowered to a fixed startup stub that exits with
`entry-witness-abi-invalid` (25); the checker admits exactly those two
instruction words and nothing that exits any other way.

## Add an Executable Scenario

Place a `*.scenario.json` file under the package's `tests/` directory. The v1
schema names the confined source file, CKB target profile, entry, initial live
Cells, ordered replacement steps, dependencies, headers, `since`, witnesses,
limits, and an exact expectation.

See `examples/scenario_basics/tests/pass.scenario.json` and
`assertion-failure.scenario.json` for runnable positive and exact-negative
fixtures. Scenario sources intentionally stay in the same `tests/` directory:
v1 rejects absolute paths and parent traversal instead of letting a fixture
escape its evidence root.

A minimal positive shape is:

```json
{
  "schema": "cellscript-test-scenario-v1",
  "name": "main-succeeds",
  "source": "main.cell",
  "target_profile": "ckb",
  "entry": { "kind": "action", "name": "main", "args": [] },
  "initial_cells": [],
  "steps": [{
    "name": "run-main",
    "consumes": [],
    "outputs": [],
    "cell_deps": [],
    "header_deps": [],
    "since": {},
    "witnesses": [],
    "expectation": { "status": "pass", "result": "()", "runtime_error": null }
  }],
  "limits": {
    "max_steps": 1000,
    "max_cycles": 10000000,
    "max_transaction_bytes": 65536,
    "minimum_cell_capacity": 100000000
  },
  "oracle": null
}
```

Negative scenarios use `status = "runtime-error"` and must match both the
registered numeric `CellScriptRuntimeError` and its stable name. Unknown fields,
path escape, duplicate or stale Cell names, ambiguous indexes, invalid scripts,
and unsupported evidence requests fail before execution.

## Run Both Evidence Tiers

```bash
cellc test --backend simulator --frozen --offline
cellc test --backend ckb-vm --frozen --offline
cellc test --backend all --frozen --offline --json
```

The simulator is deterministic development feedback and is labelled
`development-non-consensus`. CKB-VM execution is labelled
`authoritative-runtime`. `cellc test` cannot report executed success without a
backend and an executable scenario; `--no-run` is the explicit compile-only
escape hatch.

The simulator follows the VM where it used to be more forgiving. Division by
zero and a shift by the width of the value exit with the VM's runtime errors,
unsigned arithmetic wraps to the width its operands state, and an overflow of
`u128` exits. A traced value such as a created Cell is not counted as true: a
condition or an operation that needs one reports `unsupported`. Two
scenarios in the executable-test documentation hold the same exit on both
backends.

The v1 runner validates multi-step live-Cell bookkeeping: consumed names become
dead, declared outputs become live, and `prior_output` must name a Cell consumed
by the same step. The current CKB-VM backend executes no-argument ELF entries.
It does not yet inject scenario Cells into CKB syscalls. Transaction-shaped
entries must point at the separate stateful CKB oracle and must not be relabelled
as v1 CKB-VM scenario coverage.

## Read Coverage Conservatively

The JSON report binds the compiler, artifact, compatibility profile, checker
policy, lowering record, source map, backend, and evidence tier. Coverage lists
declared and observed entries, lowering blocks, ProofPlan links, runtime errors,
syscalls, and source-linked instruction ranges.

Only the observed entry and exact runtime outcome are promoted. The presence of
an unexecuted branch, ProofPlan obligation, or syscall in metadata is not test
coverage.

## Registry and Production Boundaries

A generic CKB Registry bundle with `source`, `executable`, and `abi` remains
`hash_bound`. CellScript structural admission is opt-in and requires the
complete `metadata`, `lowering_record`, and `source_map` set; partial verified
sidecars fail closed. The least-privilege Registry worker records the checker
version, policy, and report hash as `structurally_verified` evidence without
loading the compiler.

Neither structural Registry admission nor local scenarios replace builder,
dry-run, deployment, commitment, or confirmation evidence. Use the full release
gate only when making a production CKB claim.

## Next

Use [Metadata Verification and Production Gates](Tutorial-06-Metadata-Verification-and-Production-Gates.md)
to place these results in the full evidence ladder, and
[Packages and CLI Workflow](Tutorial-04-Packages-and-CLI-Workflow.md) for the
complete package lifecycle.
