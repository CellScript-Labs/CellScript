# Bounded finance client

These application helpers use the ordinary protocol packages in
[`../finance`](../finance/README.md). They are public source examples, with
generated Cell-data and entry-witness encoders, checked ProtocolBundle
construction, the existing CKB adapter and upstream secp signing. They do not
replace those encoders, the on-chain verifiers or node validation.

`quote.rs` owns the admitted numerical domain and pure quotations:

- `initialise`, `deposit` and `withdraw` account for the permanently locked
  1000-share minimum, proportional mint/burn and unused asset refunds.
- `swap_exact_in` and `swap_exact_out` handle both directions. Exact output
  returns only the desired amount, caps actual input and identifies the unused
  input and output rounding retained by the pool.
- `route_exact_in` and `route_exact_out` accept exactly two `RouteLeg`s. Each
  includes its full pool and asset identities, direction and resolved state.
  Duplicate pools and disconnected asset paths reject. Intermediate amounts
  agree exactly; exact output is quoted backward from the last pool.
- `order_entitlement` and `fill_order` use the cumulative ceiling rule. An
  overpayment is a donation, not credit against a subsequent fill. Zero
  entitlement increments reject, including terminal dust.

[`concentrated_pool.rs`](concentrated_pool.rs) derives pool Type identity from
the complete creation input, state output index and canonical configuration.
It verifies the state key and exact Type and Lock of a live Cell candidate,
then reads the fixed fee, tick spacing, revision and occupied capacity. Query
the intended chain for the live Cell before using this result.

[`concentrated_positions.rs`](concentrated_positions.rs) quotes principal and
position fees from a supplied snapshot. The Q32 principal quote rounds
deposits up and withdrawals down. The Q64 fee quote uses the lower-inclusive,
upper-exclusive range, carries fractional accrual between collections and
tracks inactive donations as idle surplus. These calculations run off-chain.

[`concentrated_swaps.rs`](concentrated_swaps.rs) quotes across the ordered
initialized ticks in a supplied snapshot. It tracks rounded input and output,
the next active liquidity, principal balances, fees and fee growth at each
crossing. An exact-output quote must deliver the full requested amount within
the input cap. The stop reason identifies limit price, step budget, depleted
liquidity and amounts too small to move the encoded price. The quote stops at
liquidity gaps. At an exact tick, the start snapshot uses the liquidity on the
right. Leftward traversal applies the crossing when a step actually leaves
the boundary.

The SDK tests compare all 8,193 tick prices and 104 accepted swap-step vectors
with the independent model shared by the CKB-VM arithmetic suite. The
multi-step tests cover both directions and amount modes across two tick
pages. A three-step fixture quotes 4,864 gross input, 4,752 output and 16
fee units at 30 basis points. The complete transaction path for concentrated
swaps remains a separate roadmap item.

Quotation is based on supplied state. Resolve the actual live predecessors and
complete Script identities before construction, and bind the final signed
transaction to the immutable user intent. The ordinary Type/Lock groups enforce
their own pricing, custody, supply and recipient rules against that transaction.

`recovery.rs` checks actual resolved owner assets, recipients, net debits, fees
and capacity against the immutable intent. `journal.rs` records a durable
operation identity and exact unsigned/signed transaction bytes. Resuming an
operation whose submission began permits observation of the original hash;
it does not create another payment. The [recovery contract](../../docs/CELLSCRIPT_FINANCE_RECOVERY.md)
defines the state machine and its concurrency and reorganisation boundaries.

The runnable public SDK example and exact local-node commands are in
[`../ckb-sdk-builder`](../ckb-sdk-builder/README.md#disposable-financial-node-example).
It pins the node source/binary, resolves genuine deployed CellDeps, constructs
the formal bundle, signs with the upstream SDK, preflights and actually submits
transactions to its disposable node. Its report separates client fault
injection, node observations and confirmation depth.

Focused independent checks from the repository root are:

```bash
cargo test --locked -p cellscript --test finance_math -- --nocapture
cargo test --locked -p cellscript --test finance_quotes -- --nocapture
cargo test --locked -p cellscript --test finance_protocol -- --nocapture
cargo test --locked -p cellscript --test finance_orders -- --nocapture
cargo test --locked -p cellscript --test finance_concentrated_positions --test finance_concentrated_swaps
```

`finance_quotes` uses an independently written Node BigInt model; exact-output
input is also found by monotone integer search. `finance_protocol` and
`finance_orders` execute full transactions with real asset policies and
standard signatures, including hostile builder cases. Generated evidence lives
under `target/finance-protocol-evidence/`. On 2026-11-07 the maintainer cancelled
the mandatory named outside-developer reproduction/report/transaction-evidence
requirement in #55/#60. External reproduction is optional; these internal runs
do not claim it. Independent security review and other requirements remain.
No gates or CI were requested for this work; their acceptance remains pending.
