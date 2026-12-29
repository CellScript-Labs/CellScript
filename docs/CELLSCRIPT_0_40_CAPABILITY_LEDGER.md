# CellScript 0.40 capability acceptance

The [ledger](../tests/fixtures/capability_ledger.json) records the original
Authoring v17 scope of the 0.40 development line. Beta 1 and [0.40.0](releases/CELLSCRIPT_0_40_RELEASE_NOTES.md) use authoring-v18.
Publication leaves the pending decisions below unchanged. The
[implementation baseline](https://github.com/CellScript-Labs/CellScript/commit/88c25a0f9511b1ae1329a76b8d86f34b1320374c)
precedes the acceptance changes. The first preview uses 0.40.0-alpha.1. The exact Git commit under test belongs in the gate and
test receipts. The baseline does not select a final release commit.

## Acceptance scope

Of 39 entries, 38 are required. Issues #7 through #27 retain their
[original bounded scope](CELLSCRIPT_0_30_CAPABILITY_LEDGER.md), with
#22 deferred. Their earlier dispositions describe that scope. Earlier deployments and issue closure
do not establish acceptance for this line. The following 18 additions cover implemented
paths. Each ledger entry links to the source of its acceptance criteria,
test owners, evidence and exclusions.

| Issues | Check against the candidate | Evidence to compare |
| --- | --- | --- |
| #109, #133, #139 | Recipe roles, shared outputs, exact producing groups and artifact admission | [Recipe](CELLSCRIPT_RECIPE_DESIGN.md), [results](../tests/cli/recipe_results.rs) and [bundle tests](../tests/cli/protocol.rs) |
| #121 | Wide fixed sum results across retained and inlined calls, canonical storage and checker agreement | [Paired results](reports/0.40/FIXED_SUM_RESULTS.md) and [linked tests](../tests/zero_cost_abstractions/sum_results.rs) |
| #123, #128 | Public typed views, source provenance and coordinates through helpers | [Visibility](../tests/edition_contract.rs) and [read checks](../tests/structured_witness_views.rs) |
| #143, #150 | First failure, error identity, malformed and absent input, terminal read failures | [Failure ABI](../tests/lock_artifacts.rs) and [wire controls](../tests/support/finance_batch_wire_failures.rs) |
| #144, #145, #152 | Witness ownership, signing order, message domains, CPC execution and recovery | [Signing evidence](reports/0.40/SIGNING_TRANSCRIPT.md) and [SDK contract](CELLSCRIPT_SIGNING_TRANSCRIPT.md) |
| #147, #148 | Resource lifecycle, effect inference, concrete conflicts, visibility and package interfaces | [Scheduling](reports/0.40/SCHEDULER_INSTANCES.md) and [source contract](CELLSCRIPT_SOURCE_CONTRACT.md) |
| #149, #155 | Actual field reads, checked bounds and independent 96 and 104 byte encodings | [Wire fixtures](reports/0.40/BATCH_WIRE.md) and [context reads](reports/0.40/CONTEXT_READS.md) |
| #151, #154 | Fixed byte concatenation, snapshot order and literal patterns at each width | [VM vectors](../tests/structured_vectors.rs) |
| #153 | Verifier identity, argument delivery and transport versus child exit | [Verifier scenarios](../tests/trusted_external.rs) |

For #145, check checkpoint recovery and final wallet coverage separately
from the CPC verifier, authority choice and committed transaction. The
ledger requires evidence for both. Recipe acceptance covers the implemented
compositions. The broader [Financial Roadmap II proposal](https://github.com/CellScript-Labs/CellScript/issues/182)
has separate criteria. The [translation replay](reports/0.40/TRANSLATION_REPLAY.md)
identifies which SDK checks were skipped and which paths reached a node.
Identical ELF files cannot establish deployment coverage.

## Recording a decision

On 2026-12-15 the maintainer removed independent human review as a
condition of acceptance. The ledger, business families and cryptographic
matrix have no assignment, sign-off or waiver field. No audit is claimed.
Independent artifact verification, SDK agreement, execution measurements,
reproducibility and actual network evidence retain their own checks.

Record the candidate commit, capability IDs, tests, negative controls and
remaining limitations. The ledger still requires repository gates,
selected network evidence and the release decision. Each must pass.
The [business corpus](../tests/fixtures/business_corpus.json) binds the
ledger digest separately and covers the linked design and evidence files
in its inventory. The inventory excludes its own file referenced by #26.
After an intentional scope change, inspect the ledger and the inventory
diff together. Regenerate with the existing tool from the repository root.

```sh
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus --write
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus --release
```

Both release modes require accepted scope, stable required entries,
completed dispositions and all three release requirements. The corpus,
cryptographic matrix and selected network checks remain separate
requirements under the [gate policy](CELLSCRIPT_GATE_POLICY.md).
Run CI, Backend and Release on the same clean candidate and retain their
actual exit statuses. A new candidate needs its own receipts. Publication
and the final commit freeze remain separate maintainer decisions.
