# Myelin Handoff Contract

`integrations/myelin/cellscript-handoff-contract.json` records the current
compiler, Edition 2027 authoring-v18 profile, metadata 82, lowering v16 and typed semantics v19
and source-map v4 boundary. The external adoption state is pending an exact
release pin. Source, binary, artifact and checker digests must be supplied by
an actual build; this file is a contract, not an adoption attestation.

The compiler emits untrusted access templates. Myelin owns authenticated concrete
Cell resolution, scheduler sidecars and transaction identity binding. The CKB
runtime and canonical witness placement stay explicit. Admission requires exact
source/artifact/checker bindings and the receiving system's production gate.

## Instance scheduling cutover

The [current scheduling contract](CELLSCRIPT_SCHEDULER_HINTS.md) requires
the receiving scheduler to resolve the actual transaction. The reference
adapter covers direct dependencies and rejects unresolved selectors for
parallel scheduling. Myelin retains responsibility for authenticated binding.

At Myelin revision `199f8dcc16fff906977fa72744f306c5ffdda902`,
`integrations/cellscript/adapter/src/lib.rs` consumes an effect category,
a parallelism flag and a top-level access index. It treats a false flag
as a global barrier. Current CellScript emits structured EffectFacts,
`serial_required` and `provenance.index`. Keep the toolchain mismatch
rejection in place. A missing field must never default to a parallel
candidate. Before adopting a new pin, test both same-Cell and logical
alias conflicts, read/read, distinct instances, unresolved selectors and
the explicit barrier with authenticated CellTx inputs.

The [v17 adapter comparison](reports/0.40/SCHEDULER_INSTANCES.md#myelin-reader-check)
exercised the pinned Myelin reader with actual compiler output.
It rejected all five actions before producing a scheduler template.

A tracked-source search of Stem at
`2b534a6eef0f34bf69a7ee92a6eabcc1d7c0f619` found no direct reader of
the removed fields in Rust or a CellScript toolchain lock. Neither
external repository was repinned. External adoption remains pending.
