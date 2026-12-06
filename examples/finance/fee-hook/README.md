# Governed fees and per-swap decisions

A dynamic-fee deployment pins the FeeState Type and its holding Lock in the
Pool Lock. Genesis binds the FeeState to the full native Pool Type ID and an
immutable governor Lock hash. The policy starts at epoch zero and copies the
pool's initial basis-point rate into both rate fields. The pool's existing
144-byte `CSARGv1` entry remains the contract for fixed-fee deployments. The
dynamic entry appends a quoted rate and epoch to that payload.

The governor updates the two rates in an isolated transaction that consumes
the authentic FeeState and an input under the pinned governor Lock. The
policy increments its epoch by exactly one. The update preserves the Pool
ID, governor, permission, Type, Lock, capacity and last trade record. Both
rates lie between zero and 1,000 basis points, inclusive.

## One-trade authority

The `PER_SWAP_FEE` permission lets the hook supply the configured
exact-output rate to a single exact-output trade. Exact-input orders use
the governed base rate. The trader signs the mode, slippage limits, quoted
rate and current epoch. Each trade consumes the current FeeState and
recreates it with the same policy fields. The receipt binds its result to
the spent FeeState and pool OutPoints, the actual pool successor, and the
complete `CSARGv1` entry payload. The pool continues to check reserve
custody and the trader's signed cost or output limit.

In the child route the Pool Lock checks the exact hash-bound callback word
before using the quoted rate. In the Type route the pinned FeeState Type
checks the same decision against the same signed quote. The two routes
share the policy, authority, state layout and settlement equations.

## Pricing and balances

Let `D = 10,000`, `r` be the admitted fee in basis points, `X` and `Y` the
incoming and outgoing reserves, and `g` the wallet's gross input. The fee
numerator is `g × r` and the priced-input numerator is `g × (D − r)`. Both
are expressed over `D`, so the calculation keeps the fractional input
precision until the swap rounds its result.

- Exact input pays `floor(Y × g × (D − r) / (X × D + g × (D − r)))`.
- Exact output `y` requires `ceil(X × D × y / ((Y − y) × (D − r)))`.
- The incoming reserve gains `g` and the outgoing reserve pays the settled
  output. LP supply remains fixed. The entire trading fee stays in the
  pool reserves for LP holders. Protocol and extension balances are zero
  in this profile.

The fee limit keeps `D − r` positive. The authorized rate feeds the same
pool math for both routes and leaves governor updates independent from
asset custody. The test compares signed trades to an independent BigInt
model and verifies all participating Script groups in CKB-VM.

```sh
cargo test --locked -p cellscript --test finance_protocol governed_and_per_swap_fee_decisions_match_in_both_hook_routes -- --nocapture
```
