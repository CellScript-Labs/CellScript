# Concentrated pool observation page

Two optional Type artifacts maintain the same page format for one exact
concentrated pool Type and state Lock. The `page` artifact co-spends the
pool state. The `read-only-page` artifact publishes using the live pool
state as a CellDep. Both authenticate the header that created the observed
state. Wallets use the usual pool entry points.

The first observed transition binds the page Type arguments to the first
input OutPoint, its since field, the page output index and the pool
identity. The page preserves its Type, Lock, capacity and
market identity on continuation. Its 416-byte data holds the last
creation header hash, count and three fixed-size samples. New pages
initialize every slot with the same sample. Appends shift the two newer
slots and fill the head. A query can select the populated slots using
the count.

Each append requires the next pool revision. The co-spend path executes
the pool and reserve scripts in the publication transaction. The read-only
path binds the same state through its exact Type and state Lock, checks the
creation header and reads the fixed pool layout through
`ckb::cell_dep_data::<PoolState>(index)`. It can publish while the pool
state is live. A publisher that misses the live revision loses continuity
on that page, and a new origin can begin a new sequence. Consumers select
the exact page Type hash for the sequence and market they accept.

The time domain is the raw historical CKB block timestamp in milliseconds.
Block number and timestamp must be nondecreasing. At identical timestamps
the newest observation governs the following interval. During each
elapsed interval with positive prior liquidity, the page accumulates
Q32 price, tick index, liquidity and active milliseconds. Tick indices
use the pool midpoint of 4,096. A consumer can detect a zero-liquidity
gap by comparing active time with the total window duration. It can
derive the time-weighted B-per-A price from two authenticated endpoints.

The page captures B per A. The signed tick mean comes from the biased
tick integral and its interval duration. The page retains the latest
three observations and the base pool's ordinary spending rules. This
profile has no page retirement entry. The separate price-gated escrow
verifies a historical window against the live pool on chain. Its SDK
also checks the sample's age against a caller-selected node tip.
See the [price-gated escrow](../price-gated-escrow/README.md).

The signed CKB-VM fixture publishes both pages from the same pool
predecessor under both range receipt architectures. It compares the
complete page bytes, exercises a repeated timestamp, positive-liquidity
integration and rollover, and checks rejection of an unrelated HeaderDep,
a changed integral and a skipped revision. A repeated publication of the
same live revision also fails.

```bash
cargo test --locked -p cellscript --test finance_concentrated_pool observation_page_rolls_verified_samples
cargo test --locked -p cellscript --test finance_concentrated_pool observation_page_pairs_frozen_developer
```

From this package, select Developer frozen-source admission or explicit
Architect production verification after locking the source closure. Use
`page` for co-spend or `read-only-page` for dependency-based publication.

```bash
cellc lock
cellc check --frozen --artifact read-only-page --deny-fail-closed
cellc build --frozen --artifact read-only-page --deny-fail-closed --artifact-assurance compiled
cellc gen-builder --frozen --artifact read-only-page --target typescript --output build/sdk-developer
```

For Architect acceptance, emit and verify the independent evidence from the
same frozen package.

```bash
cellc build --frozen --artifact read-only-page --production --artifact-assurance independent
cellc gen-builder --metadata build/main.elf.meta.json --target typescript --output build/sdk-architect
cellc verify-artifact build/main.elf --production --verify-sources
```

[Paired private-node acceptance](../../ckb-sdk-builder/README.md#authenticated-price-observation-pages)
