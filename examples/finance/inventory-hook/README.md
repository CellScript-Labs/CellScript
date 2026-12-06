# Inventory quote hooks

The two entry artifacts run the same ordinary linear inventory quote against a
spent book and its proposed successor. The request is the pool entry witness.
It specifies the direction and amount mode, amount, limit, charge, rebate,
and expected quote hash. The book pins the curve parameters and fee schedule.
Both entries check the pool Type identity, holding Lock, capacity, revision,
and exact successor book. The quote includes the actual upfront debit, payout
and separate rebate, as well as the fee split and unused input.
[Pricing contract](../inventory-curve/README.md)

The child writes the canonical 81-byte quote with `pipe_write_packed`. The
caller checks the declared CellDep identity, exact byte count, stream
closure, child exit code and expected quote hash.
[Child result ABI](../../../docs/CELLSCRIPT_TRUSTED_EXTERNAL_VERIFIERS.md)

The receipt Type checks the same quote against a 113-byte receipt containing a
32-byte operation hash and the 81-byte quote. The operation hash binds the pool
Type, spent OutPoint, both book data hashes and the entry witness. The caller
checks the receipt Type code and pool argument, exact extent, operation hash
and quote hash. The holding Lock controls later receipt reclamation.

The signed comparison uses a native owner Lock and the generated fixed Cell and
entry witness encoders. It covers both directions and amount modes, including
unused input, a charge and a rebate. Re-signed rejection cases change the
successor book, each quote field, the signed limit, and either the child CellDep
or the receipt operation hash. The same holder also spends an accepted receipt
in a separate signed transaction. The measurements here cover signed quote
verification and book succession. The live settlement profile extends the
comparison to reserve custody, actual wallet debits and credits, and
extension vault settlement.
[Alternate-curve settlement](../inventory-settlement/README.md)
[Comparison fixture](../../../tests/support/finance_inventory_hooks.rs)

The opt-in liquidity controller uses `adjustment_child` or
`adjustment_receipt` for its liquidity and extension operations. Their
separate 81-byte `InventoryAdjustment` result names new inventory and stock,
stock credited and debited, gross B wallet debit and payout, B extension
credit and debit, and A extension debit and wallet payout. The receipt
operation hash binds the adjustment mode through the exact entry witness.
The liquidity controller independently reconstructs the result from the
enforcing asset groups and their observed balances.
[Owner-funded liquidity contract](../inventory-settlement/README.md#owner-funded-liquidity-and-extension-collection)

```sh
cargo test --locked -p cellscript --test finance_protocol child_and_receipt_admit_the_same_signed_inventory_quotes -- --nocapture
```
