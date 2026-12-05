# Authenticated concentrated-liquidity tick index

This verifier library implements the sparse index proofs in
[FIN-13](https://github.com/CellScript-Labs/CellScript/issues/63).
It imports as an ordinary CellScript package. The authenticated root belongs to
the pool state. The pool's position and swap paths supply the actual pool
Type hash and the root of the spent state.

## Representation

Tick indices are the arithmetic package's offsets 0 through 8,192 inclusive.
A binary tree has 14 levels, with one leaf per index. The low six bits select
a leaf within a 64-tick logical page. The rest select the page. Indices above
8,192 can never be initialized. Empty leaves and empty subtrees have a
32-byte zero digest, so deleting the last leaf in a page also removes that
page from the commitment. The on-chain root stays 32 bytes regardless of
occupancy.

An initialized leaf is CKB BLAKE2b-256 over the bytes below in order.
Integers are little-endian and the Boolean is one byte.

| Field | Bytes |
| --- | ---: |
| Leaf domain tag 0 | 1 |
| Full pool Type Script hash | 32 |
| Tick index | 8 |
| Gross liquidity | 16 |
| Net liquidity magnitude | 16 |
| Negative net flag | 1 |
| Fee growth outside, asset A | 16 |
| Fee growth outside, asset B | 16 |

Gross liquidity is at most 1,000,000,000,000, and the net magnitude is
at most gross. A zero net magnitude has a false sign. An empty leaf carries
zero in every field. A nonempty branch hashes `1 || left || right` using
the same CKB hash. The distinct tags separate leaf and branch commitments.
The initial root is zero.

## Proofs

- An update uses the same 14 ordered siblings with the old and new leaf
  values. Both supplied roots must match. The siblings bind every other
  subtree, and the leaf includes its exact index and pool identity.
- A nearest-tick proof authenticates the pivot value and the initialized
  candidate against one root. The candidate lies strictly in the requested
  direction. Below the first common ancestor, the rightward siblings of the
  lower endpoint and the leftward siblings of the upper endpoint partition
  the open interval. Each must be empty.
- An exhaustion proof authenticates the pivot and proves every sibling
  subtree in the requested direction is empty.

Each path is exactly 448 bytes ordered from the leaf sibling to the root
sibling. A nearest proof supplies two paths. The index fixes these per-proof
costs even for a dense tree. The transaction caller owns the number of
proofs per operation and checks tick spacing, liquidity deltas and fee
semantics before accepting a new root.

The [Rust quote SDK](../../finance_client/concentrated_tick_index.rs)
reconstructs this root from the complete initialized tick set and the pool's
full Type Script hash. It keeps populated nodes at each level and supplies
canonical empty siblings when composing a path. The SDK checks the
reconstructed root against the observed pool state before exposing the
ordered ticks or the path builder. An initialized set may have up to 8,193
ticks under the current arithmetic domain. The root also covers each
initialized tick's liquidity and both fee growth values.

## Verification

```sh
cargo test --locked -p cellscript --test finance_concentrated_tick_index -- --nocapture
```

An independent Rust model builds complete tree levels and uses an ordered map
to find the true next boundary. The suite checks empty, sparse and fully
populated trees, both directions, adjacent and widely separated pages,
initialization and deletion, and the maximum admitted index. Negative cases
include authentic endpoint proofs that omit a nearer tick, forged empty
siblings, another pool, stale roots, reordered levels, wrong successor roots,
duplicate endpoints, malformed liquidity and truncated or oversized proofs.

| Entry | Model cases | ELF bytes | Max encoded witness payload bytes | Max successful VM cycles |
| --- | ---: | ---: | ---: | ---: |
| Single-leaf update | 9 | 15,416 | 698 | 224,302 |
| Nearest initialized tick | 40 | 16,512 | 1,123 | 237,582 |
| Directional exhaustion | 9 | 15,304 | 598 | 125,162 |

The independent artifact checker validates all three fixtures. The full-tree
oracle compares 39 SDK-produced boundary proof witnesses byte for byte before
the VM executes them. A separate oversized and truncated witness check makes
the total 60 CKB-VM executions. Complete financial transactions still need
the pool to authorize tick mutations and bind their roots to the state
Cell lifecycle.
