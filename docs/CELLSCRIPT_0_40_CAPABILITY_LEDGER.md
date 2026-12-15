# CellScript 0.40 capability review

The [ledger](../tests/fixtures/capability_ledger.json) covers Authoring v17
on the 0.40 development line. Its [implementation baseline](https://github.com/CellScript-Labs/CellScript/commit/88c25a0f9511b1ae1329a76b8d86f34b1320374c)
precedes the review changes. The package version can remain at 0.33.0-alpha.2
during review. The exact Git commit under test belongs in the gate and
review receipts. The baseline does not select a final release commit.

## Review scope

Of 39 entries, 38 require review. Issues #7 through #27 retain their
[original bounded scope](CELLSCRIPT_0_30_CAPABILITY_LEDGER.md), with
#22 deferred. Their earlier dispositions describe that scope. Closed
issue numbers, previous deployments and earlier review waivers carry
no approval for this line. The following 18 additions cover implemented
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

For #145, review checkpoint recovery and final wallet coverage separately
from the CPC verifier, authority choice and committed transaction. The
ledger requires evidence for both. Recipe review covers the implemented
compositions. The broader [Financial Roadmap II proposal](https://github.com/CellScript-Labs/CellScript/issues/182)
has separate criteria. The [translation replay](reports/0.40/TRANSLATION_REPLAY.md)
identifies which SDK checks were skipped and which paths reached a node.
Identical ELF files cannot establish deployment coverage.

## Recording a decision

Reviewers should identify the candidate commit, the capability IDs,
the evidence examined, the negative controls repeated and any remaining
limitations. Record the actual reviewer in each required entry. A pending
assignment, a test result or a historical waiver cannot establish an
independent decision. Only a maintainer decision specific to this line
can authorize a review waiver. The other three requirements cannot be
waived. The ledger remains a candidate until the reviews, repository
gates, selected network evidence and release decision are recorded.

The [business corpus](../tests/fixtures/business_corpus.json) binds the
ledger digest separately and covers the linked design and evidence files
in its inventory. The inventory excludes its own file referenced by #26.
After an intentional review change, inspect the ledger and the inventory
diff together. Regenerate with the existing tool from the repository root.

```sh
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus --write
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus --release
```

Both release modes require accepted scope, stable required entries,
completed dispositions and the independent review decision. The corpus,
cryptographic matrix and selected network checks remain separate
requirements under the [gate policy](CELLSCRIPT_GATE_POLICY.md).
Run CI, Backend and Release on the same clean candidate and retain their
actual exit statuses. A new candidate needs its own receipts. Publication
and the final commit freeze remain separate maintainer decisions.
