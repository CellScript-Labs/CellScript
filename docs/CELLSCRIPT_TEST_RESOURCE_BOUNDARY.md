# Test resources and measured fixture candidates

CLI tests that compile bundled examples use a private copy of the example tree.
The copy retains dependency-relative paths and source/lock bytes, excludes
generated output/cache directories, and rejects symlinks. Each test owns its
build products and cleanup. The copy regressions check two independent copies
and preservation of pre-existing source and output files.

The CLI behavior files under [`tests/cli/`](../tests/cli.rs) are included in the
original `cli` integration target. They retain exact test names, feature/platform
attributes, the Cargo-selected executable and existing gate selectors. Shared
helpers remain in `cli.rs`; package copies belong to
[`fixtures.rs`](../tests/cli/fixtures.rs). Splitting source ownership does not
establish independent process, Cargo-build or global-cache isolation.

The compiler's 417 integration cases are grouped by lowering, lifecycle, value,
metadata, CKB and package behavior under `src/compile_pipeline/tests/`. They retain
the original `crate::tests` identities and shared helpers. Mechanical source
checks preserve every attributed test item and the complete 1,137-test library
inventory; relative source includes resolve the same files.

Keep `--test-threads=1` for both `cli` and `ickb_diff`. The gate retains those
flags. No parallel execution claim follows from these file moves or from
deterministic binary selection.

Shared standalone authoring modules live under
[`tests/syntax_combo/authoring/`](../tests/syntax_combo/authoring/), with negative
sources under [`tests/syntax_combo/seeds/`](../tests/syntax_combo/seeds/).
Native, WASM and distributed-browser owners read these same source bytes.
Keep them outside `tests/fixtures/`: package scenario sources in that directory
discover neighboring `.cell` modules recursively, so independent module names
and expected parser failures would contaminate otherwise valid scenario builds.
The syntax matrix names the positive sources explicitly and retains the negative
sources' rejection-phase and diagnostic checks.

## Ordinary iCKB tests

Ordinary tests read two immutable evidence sets. The production gate checks
the historical `ickb_diff/matrix.json`, claim manifest and original binaries.
Current VM executions use `ickb_diff/regression-0.40/matrix.json` in the
benchmark submodule. A missing row or a changed stable execution field fails.
No environment variable can accept a fixture, select a baseline or write it.

The [regression checks](../tests/ickb_diff/regression.rs) pin both export
digests, reconstruct the second export using only recorded context hashes
and enforce the historical scenario inventory and expected decisions.
Fresh executions require both transaction context hashes to be canonical.
Only those two values can vary. The regression matrix must retain
`NOT_PROVEN` and `production_equivalence_claim = false` and must fail
the production validator.

The [187 measured cases](../tests/ickb_diff/measured_cases.rs) form one definition
inventory shared by the ordinary tests and the explicit exporter. The original
`ickb_diff` target and test identities remain. Matrix comparison and candidate
capture are owned by [`measurement.rs`](../tests/ickb_diff/measurement.rs).

```bash
cargo test --locked -p cellscript --test cli -- --test-threads=1
cargo test --locked -p cellscript --test ickb_diff -- --test-threads=1
```

### Multiple failing Type groups

The wrong-owner mint cases exercise one and two receipt inputs. The pinned
verifier visits Type groups in Script hash order. Rebuilding an executable
can change that order. Both fixtures run the receipt Type and the xUDT Type
separately, require measured exits of 48 and −52 respectively, then check
the transaction exit against the first group in hash order. The recorded
transaction error remains part of the full matrix comparison. A deployment
change still requires review of the measured evidence.

## Explicit candidate export

Initialize the benchmark submodule before executing its original binaries.
This ignored maintenance entry runs every measured case, retains their existing
status/resource assertions, and requires coverage of every executed baseline
row:

```bash
cargo test --locked -p cellscript --test ickb_diff measurement::export_candidate_matrix -- --ignored --exact --nocapture --test-threads=1
```

Only that entry owns the thread-local capture. Capture is cleared on completion
or unwind and cannot be enabled by environment variables. A successful export
creates a new file under a unique `target/ickb-candidates/measured-*/` directory
and prints its path. It never overwrites the checked-in matrix. The candidate
sets `equivalence_status = NOT_PROVEN` and
`production_equivalence_claim = false`; measurement does not approve a baseline
change or confer production equivalence.

The exporter replaces the historical `equivalence_evidence.cellscript_source_commit`
with the clean compiler checkout's revision at measurement time. A dirty
checkout, a source archive or unavailable Git information yields JSON `null`.
The exporter never borrows an enclosing repository's revision. It checks the
observed revisions and the hashes of the input matrix, claim manifest and
compiler lockfile before and after the measurements.

The adjacent `provenance.json` records these inputs, the test executable's
SHA-256 and the exact candidate file's SHA-256. Recompute those digests before
review. The revision describes the checkout during measurement. The executable
digest identifies the runner and does not establish a reproducible build.
Raw transaction context hashes remain in the candidate and can vary between
runs. The historical mode and full row evidence remain available for comparison.
An unapproved candidate must fail the production equivalence gate.

Review any intentional fixture change separately, including every measured
identity, outcome and resource ceiling. Coordinated changes to benchmark data
must still follow the submodule procedure in [AGENTS.md](../AGENTS.md).
