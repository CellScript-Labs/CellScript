# Owner-funded native pool storage

The storage page keeps authenticated snapshots for a native CKB/token pool.
It has its own Type and uses the funding owner's ordinary signed Lock. The
binding commits the full owner Lock, pool Type and pool controller Lock.
The Type args derive from the first input, page output index and binding,
so an unrelated creation cannot restart the same page after closure.

Opening records one live pool snapshot at the minimum occupied capacity.
Expansion retains that record and appends a newer pool revision and its
complete data hash. Each new record uses a live CellDep with the expected
Type ID, controller and native/token state. Contraction keeps the newest
record and releases the extra capacity. Closing returns the remaining
capacity. Both refunds go to untyped, empty-data change under the original
owner Lock. Contraction and closure can recover storage even if the owner
has no current pool observation.

| Mode | Input page bytes | Output page bytes | Capacity accounted to the owner |
| --- | ---: | ---: | --- |
| Open | 0 | 72 | Fund measured output occupancy |
| Expand | 72 | 112 | Fund the 40 CKB occupancy increase |
| Contract | 112 | 72 | Recover 40 CKB |
| Close | 72 or 112 | 0 | Recover full measured input occupancy |

The wallet supplies one to four plain CKB inputs. Every input has the same
owner Lock. Let `F` be their total capacity, `P` the previous page occupancy,
`N` the next occupancy, `R` the refund/change and `f` the exact fee. The
Type requires `F + P = R + N + f`, `F >= f`, and `f <= 100,000,000`
shannons. It also checks the actual change Cell occupancy. Page capacity
always equals occupied capacity. This keeps trade principal, claim backing,
LP inventory and network fee funding separate. The SDK uses the generated
fixed-data codec and computes occupied capacity from the actual Scripts and
data bytes. The compact page contains one named `latest` record. The
expanded page contains the named `first` and `latest` records in that
order. Each snapshot occupies exactly 40 packed bytes. [CKB Cell layout](https://docs.nervos.org/docs/tech-explanation/cell)

## Deployment boundary

The existing market keeps a 264-byte state Cell and two authenticated
reserve siblings. Its verifier requires a state successor and preserves the
native reserve's occupied capacity. The storage page can grow without
consuming that state or moving either reserve. A dependent transaction
still requires the referenced pool Cell to be live at admission, so a
concurrent trade can make a new snapshot transaction stale. A consumer
matches the page to its exact pool Type and controller when reading it.

The market retains its permanently locked minimum LP supply. Closing the
snapshot page retires storage that the page owner funded. A new market can
use the [retirement deployment](../native-pool-retirement/README.md) to
specify who receives its residual inventory and when the minimum shares
can be burned.

## Reproduce

Run the signed VM fixture from the repository root.

```bash
cargo test --locked -p cellscript --test finance_protocol \
  native_pool_snapshot_page_grows_and_refunds_only_the_signed_storage_owner -- --test-threads=1
```

The private-node `native-pool-storage` fixture uses the same generated ABI,
opens a page from four fragments, submits a signed native swap and checks the
page lifecycle and rollback. Run it in both assurance modes with the same
pinned node and `cellc`. The Developer run uses the SDK default. Select
`--artifact-assurance independent` in the Architect run.
[Pinned node and paired checker commands](../../ckb-sdk-builder/README.md#native-pool-storage-capacity)
