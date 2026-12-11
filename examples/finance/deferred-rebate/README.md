# Funded deferred inventory rebates

The opt-in inventory controller can reserve a bought-asset rebate for a
future transaction. It checks the ordinary swap against the trader's signed
liquid output and debit limits and moves the separately signed rebate from the
existing extension reserve into a dedicated Cell. The trader can redeem that
Cell independently of the pool. The trader and extension authority can also
cancel it together, returning the token amount to the authority and the
Cell's storage capacity to the trader.

Issuance requires the after-swap callback and its separate result permission.
The amount is bounded by the configured rebate cap and the physical reserve.
A deferred result and an immediate after-swap result are mutually exclusive.
Any before-swap charge or rebate still follows its own permission and limit.
Both traders and authorities sign the exact entry and transaction. The
104-byte deferred entry adds one unsigned rebate amount immediately before
the expected immediate-quote hash.

The holding Lock commits the operation version, pool identity, spent book
OutPoint, predecessor and successor book hashes, signed entry, both owner
Lock hashes, exact asset Type and amount. The rebate Cell carries the
ordinary 16-byte typed asset amount. A client identifies the promise by the
issuance OutPoint and retains the terms derived from that signed transaction.
The closing witness reveals those terms. Redemption returns the exact held
Type, amount and capacity to the beneficiary's Lock. Cancellation requires
both exact signer Locks, funds the authority's output from its distinct
capacity input, and returns the held capacity to the beneficiary. Both
paths consume the same single-use Cell.

The exact-child and receipt Type routes verify the same immediate curve quote
and use the same controller logic to reserve the additional amount. The
callback receipt and the funded rebate are separate Cells with distinct
purposes. Existing inventory profiles continue to deliver their configured
returns within the trade transaction.

[Generated record encoder and rebate terms](../../finance_client/deferred_rebate.rs) · [Pinned-node commands](../../ckb-sdk-builder/README.md#funded-deferred-inventory-rebates)
