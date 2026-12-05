# Bounded concentrated swap settlement

The swap receipt and concentrated pool Types settle a wallet-funded trade
against the live pool and its two reserve Cells. The
[pool deployment](../concentrated-pool/README.md) pins the receipt Type ELF in
its key. The receipt binds the full pool Type hash, consumed pool OutPoint and
trader's Lock. The ordinary wallet Lock runs over the same transaction.

The receipt selects a direction, an amount mode, a specified amount, an
amount bound and a Q32 square-root price limit. Mode 0 spends up to the specified
amount of A for B and requires the minimum output. Mode 1 does the same from
B to A. Modes 2 and 3 require the specified output in those respective
directions and enforce the maximum input. Remaining funding returns to the
same wallet. The wallet can spend the receipt separately to recover its
capacity in a plain Cell.

The receipt checks the principal and position-fee changes against the
calculated trade. Each step uses the existing price and fee rounding and uses
the current active liquidity to assign fee growth. The pool Type and reserve
Locks independently bind the custody predecessor, successor and exact
balances.

## Transaction proof

The pool and receipt retain their two-coordinate entry witnesses. Put the
swap proof in the `output_type` field of the global witness at
`max(input_count, output_count) + state_output_index`. The standard wallet
Lock includes this trailing witness in its signature. The
[Rust builder](../../finance_client/concentrated_settlement.rs) assembles the
single-pool transaction proof from an index reconstructed at the predecessor
root.
The [tick history SDK](../../finance_client/concentrated_tick_history.rs)
can reconstruct that index from the selected node's confirmed blocks and
return the paired state OutPoint and tip. Use `read_ticks_paginated` with
`ReplayLimits` for a cold scan from the pool's creation. Save that observation
with `TickSnapshot::save_checkpoint` and resume at the current confirmed tip
with `read_ticks_from_checkpoint`. Recovery checks the saved state and root,
replays subsequent transactions, and checks that the final pool Cell is live.
The private-node fixture resumes from disk and checks the index again after
re-inclusion of an identical signed swap on a replacement branch.

For a prefunded batch, supply one `SwapWitness` per trade to `swap_witnesses`
and pass the transaction's input and output counts. It places each pool
entry, receipt entry and proof at its own coordinates and rejects reused
witness slots. Each trade spends its own wallet funding Cell and creates
its own payout and any refund.

The proof consists of one to eight 1,066-byte records. Each record contains an
eight-byte little-endian boundary index, a 513-byte pivot opening, a 513-byte
candidate opening and a 32-byte successor root. An opening contains the
65-byte tick and fourteen 32-byte siblings in leaf-to-root order. A boundary
index of 8,193 represents directional exhaustion and uses a zero-filled
candidate slot in the builder. The verifier authenticates the pivot opening
and the empty subtrees in that direction.

A crossing authenticates the nearest initialized boundary and all intervening
empty subtrees. Its successor root binds the updated outside fee growth at
that boundary. The next record starts from that root. A descending trade
that reaches the exact price of a boundary with no further admissible movement
keeps the right-side liquidity and root. Descending execution from that exact
price crosses into the left side when the remaining amount can move the
price. A tape that ends with executable work remaining fails admission.

## Verification

```sh
cargo test --locked -p cellscript --test finance_concentrated_pool -- --nocapture
cargo test --locked -p cellscript --test finance_concentrated_tick_index
cargo test --locked -p cellscript --test finance_concentrated_swaps
```

The pool fixture assembles real signed CKB transactions and independently
checks the frozen package artifacts. The [implementation record](../../../docs/reports/0.36/DEFI_ROADMAP_IMPLEMENTATION.md)
tracks measured execution and the remaining integration work.
