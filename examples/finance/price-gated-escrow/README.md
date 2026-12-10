# Price-gated CKB escrow

The escrow is a Type Script for an ordinary wallet-owned CKB Cell. A
release pays at least the escrow Cell's full capacity to the configured
beneficiary. The ordinary input Lock also authorizes the spend. A refund
returns the capacity to the original Lock after the configured absolute
block-height lower bound. A separate input can supply transaction fees.

The Type arguments commit to the CKB BLAKE2b-256 hash of a fixed 208-byte
`Terms` record. The record binds the exact observation Page Type, pool
Type, pool state Lock, beneficiary Lock, timing and liquidity bounds,
price band and refund height. The release requires one escrow input, zero
continuing escrow outputs, and an untyped empty-data payment at the same
absolute transaction index as the escrow input. Each escrow input
therefore has its own payout slot. The refund uses the same payout rule
with the original Lock and a canonical absolute-block `since`.

## Verified window

Both observation publishers use the same 416-byte Page format. The
consumer selects the exact configured Page Type and reads the live Page
and the exact live pool state as CellDeps. It authenticates the page
head's historical HeaderDep and the pool Cell's actual creation header.
The pool may be at the observed revision or its immediate successor.
The policy caps the elapsed time between those two historical anchors.

The newest retained sample ends the window. The nearest earlier sample
that reaches the minimum duration starts it. The consumer checks the
maximum duration, consecutive revisions and per-interval cadence. A
window needs a positive denominator and complete positive-liquidity
coverage. Q32 B-per-A price, biased tick and liquidity each use integer
division of the cumulative difference by elapsed milliseconds. The
consumer checks the price band and mean liquidity and verifies the
56-byte quote that the SDK supplies.

The pool-anchor rule concerns historical data attached to live Cells.
The wallet separately applies an age limit against its selected node
tip. It checks the expected genesis and tip, both live OutPoints and
the canonical headers. A changed tip requires a fresh query. During
a quiet period both Cells can stay live as the chain tip advances.
The absolute refund height is a consensus lower bound. Price release
and owner refund can compete after that height. The liquidity and
cadence checks constrain the admitted window. Market depth and price
manipulation remain economic assumptions.
[CKB time feasibility](https://github.com/CellScript-Labs/CellScript/issues/72)

## Build and acceptance

Run `cellc lock` once from the package to pin its source closure. Use the
resulting `Cell.lock` for both workflows.

```bash
cellc check --frozen --artifact price-gated-escrow --deny-fail-closed
cellc build --frozen --artifact price-gated-escrow --deny-fail-closed --artifact-assurance compiled
cellc gen-builder --frozen --artifact price-gated-escrow --target typescript --output build/sdk-developer
```

The Developer build emits the ELF and its ABI metadata. For Architect
acceptance, build the same artifact with independent evidence and verify
the resulting ELF against its frozen sources.

```bash
cellc build --frozen --artifact price-gated-escrow --production --artifact-assurance independent
cellc gen-builder --metadata build/main.elf.meta.json --target typescript --output build/sdk-architect
cellc verify-artifact build/main.elf --production --verify-sources
```

The SDK query returns the typed quote, both dependency OutPoints,
their relevant chain anchors and the selected tip. It separates
insufficient samples, incomplete liquidity, policy-bound violations,
unavailable Cells, historical anchors, and a changed tip.
[SDK implementation](../../finance_client/observation_quote.rs)

The paired private-node fixture exercises both page architectures in
both assurance modes. It checks authenticated payouts, wrong quote
values, the wrong Page Type, redirected payments, a stale live-pool
anchor and the refund's exact `since` wire value.
[Paired acceptance commands](../../ckb-sdk-builder/README.md#authenticated-price-observation-pages)
