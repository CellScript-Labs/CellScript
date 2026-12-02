# Issue #90 LSP responsiveness evidence

The implementation is present on `0.36` at
[`da86cc8b1`](https://github.com/CellScript-Labs/CellScript/commit/da86cc8b1b2622ca3c87b5570216c734974c1db8).
The [session query and diagnostic worker](https://github.com/CellScript-Labs/CellScript/blob/da86cc8b1b2622ca3c87b5570216c734974c1db8/src/lsp/session.rs#L86-L176)
take a snapshot under the session lock and do workspace I/O and analysis on
blocking workers. A query checks its input revision again before returning.
The diagnostic worker checks the workspace revision before installing results
and publishes the document version with each response. The
[binding index](https://github.com/CellScript-Labs/CellScript/blob/da86cc8b1b2622ca3c87b5570216c734974c1db8/src/lsp/view_index.rs#L502-L547)
belongs to the resolved revision.

## Release-profile observations

The Edition 2027 migration changed the tracked fixture from the older
12,404-byte snapshot to 12,669 bytes. The ignored test still asserted the
historic byte length, so the two profiles stopped before timing anything. The
measurement now validates the number of role uses and reports the actual
length. The local-record variant substitutes an entire import declaration and
uses the current record syntax.

The stdio client measured 20 fresh `cellc --lsp` processes on Linux
7.3.6-3-cachyos, AMD Ryzen 9 7950X3D, Rust 1.97.1 and Node 26.13.1. The fixture
had 128 role uses, 129 returned locations, and 16 other source files in the
package, including the imported record. Opening starts after LSP initialization.
Each reference timing ends after the client receives and checks the response.
Each edit timing ends upon receipt of the relevant diagnostic publication.
The p95 is the 19th ordered observation. The OS page cache was left in its
normal state. These are wall-clock observations on one host.

| Stdio operation | p50 (ms) | p95 (ms) |
| --- | ---: | ---: |
| Open to first diagnostics | 13.94 | 15.69 |
| First references request after diagnostics | 7.85 | 8.80 |
| Repeated references request | 7.57 | 8.91 |
| Main-buffer edit to diagnostics for the new document version | 6.24 | 7.98 |
| Unsaved dependency edit to diagnostics in the unchanged main buffer | 7.61 | 9.55 |

The process checks the 129 distinct locations and equality of repeated
results. It changes a field access in the main buffer and checks for that
field's diagnostic under the updated document version. It restores the
main buffer and changes only the unsaved imported schema. The main document
reports the error for the now-missing imported field at its existing version.
The schema file on disk remains byte-for-byte unchanged.

The separate in-process Rust profiles passed all 19 measurements. The
dedicated imported case returned 129 locations in 9.150 ms on its first
query and 6.551 ms on its repeat. The matrix covered 32, 64 and 128 uses,
1, 16 and 64 other source files, and both local and imported records. The
[issue's historical measurements](https://github.com/CellScript-Labs/CellScript/issues/90)
used an older source snapshot and are recorded separately.

## Workspace reads

Even a warm query still observes unopened dependencies and manifests. A second
observation checks that the inputs remained consistent during the request.
Within an observation, the workspace shares reads and hashes. The same
fingerprint allows reuse of the parsed module graph and bindings. An editing
session can also trigger an additional observation when its epoch changes
during a query. That work allows the server to detect same-length disk edits
and unsaved dependency changes.

The [query read-count test](https://github.com/CellScript-Labs/CellScript/blob/da86cc8b1b2622ca3c87b5570216c734974c1db8/src/lsp/session.rs#L298-L312)
isolates the cost. With two open buffers and four disk dependencies it asserts
two observations, eight source reads, twelve source hashes and six source
parses. This is why a warm query can still spend time reading the workspace.

## Reproduce

```sh
cargo test --locked -p cellscript --lib lsp::
cargo test --locked -p cellscript --test lsp_responsiveness
cargo test --locked --release -p cellscript --test lsp_responsiveness -- --ignored --nocapture --test-threads=1
node tests/lsp_responsiveness/measure_stdio.mjs ./target/release/cellc 20
```

The [stdio measurement client](../../../tests/lsp_responsiveness/measure_stdio.mjs)
prints raw samples and their nearest-rank percentiles. The timing runs are
explicit. The ordinary regression checks assert behavior and exact results.
All 84 LSP library tests and four ordinary integration tests passed.
