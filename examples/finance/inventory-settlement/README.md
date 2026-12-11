# Alternate-curve inventory settlement

The inventory book and eight asset vaults are replaced together. The pool Type
binds each spent vault and its configuration Cell to the corresponding sibling
of the spent book. Their holding Lock names the exact pool Type in its
arguments. The successor Cells retain their custody Lock and exact asset Type.
The two asset Types independently enforce conservation. The configuration
pins both assets, an extension authority, and charge and rebate permissions
and caps.

| Position | Input and output duty |
| ---: | --- |
| 0 | Pool book |
| 1–2 | Curve principal for assets A and B |
| 3–4 | Trader wallets for assets A and B |
| 5–6 | LP fee balances for assets A and B |
| 7–8 | Protocol fee balances for assets A and B |
| 9–10 | Extension balances for assets A and B |
| 11 | Immutable configuration |
| 12 | Extension authority |
| 13 | Trader capacity funding and change |
| 14 | Quote receipt output in the receipt Type route |

The book, trader and extension authority carry matching exact entry bytes.
The trader and authority each sign through the pinned signature Lock.
The settlement checker reconstructs the canonical quote from the actual
principal, wallet and fee balances. The sold wallet must fund the full
upfront debit, and the sold-asset extension vault must fund the full rebate.
Changes to fee and extension balances are confined to the sold asset.
The checker reconciles the reconstructed quote with the signed amount limits
and the independently computed curve quote.

The direct, pinned-child and receipt Type controllers use the same custody
and accounting functions. The direct controller evaluates the curve in the
pool Type. The child sends the complete 81-byte quote through the declared
CellDep ABI. The receipt Type checks the same quote and binds it to the
operation and spent book.
[Inventory quote hooks](../inventory-hook/README.md)

```sh
cargo test --locked -p cellscript --test finance_protocol signed_inventory_swaps_settle_real_reserves_across_both_hook_routes -- --nocapture
```

The fixture uses the enforcing bounded test asset and native signatures.
Its Rust oracle sums individual inventory prices, then derives the whole
fee, protocol split, signed debit and payout. It archives the exact scripts,
signed transactions, fixture inputs, and verifier evidence under
`target/finance-protocol-evidence/inventory-live-{direct,child,receipt}`.
[Archive replay](../../../docs/CELLSCRIPT_FINANCE_ARCHIVE_REPLAY.md)

The pinned-node lane uses the same controller template and runs a sequence
of signed trades over actual live successors. It checks a separate
off-chain quote before building each transaction and records the balances
read from the committed outputs.
[Pinned-node command](../../ckb-sdk-builder/README.md#alternate-curve-inventory-settlement)

## Owner-funded liquidity and extension collection

The opt-in controller pins an inventory owner's complete Lock hash. The
owner and the existing extension authority sign a stock increase or decrease.
The controller also accepts a signed B donation to the extension and lets the
extension authority collect A or B into its own wallet. The stock owner and
the extension recipient are checked separately against their exact Locks.

| Mode | Operation | Signed `specified` and `limit` |
| ---: | --- | --- |
| 20 | Add unsold B stock | Exact B added and maximum gross B debit |
| 21 | Remove unsold B stock | Exact B removed and minimum gross B payout |
| 22 | Donate B to the extension | Exact B donated and maximum B debit |
| 23 | Collect the extension's B | Exact B collected and minimum B payout |
| 24 | Collect the extension's A | Exact A collected and minimum A payout |

Modes 20 and 21 can carry a separately signed B charge or rebate under the
existing permission bits and amount limits. A removal charge is a separate
upfront debit from the owner's wallet. A rebate is paid from the spent
extension vault. Modes 22–24 use dedicated transfers with both adjustment
fields set to zero. The selected amount, wallet and both asset identities
are bound by the same transaction and matching entry witnesses.

Adding stock extends the unsold tail of the existing discrete price schedule.
Removing stock contracts that tail while keeping total inventory at least one
and at least the amount already sold. Both preserve the sold units, price
schedule and A backing. Every operation
preserves the LP and protocol fee vaults and consumes the authenticated
book and its sibling vaults. The existing swap action can use the resized
book in the next transaction. Proportional LP shares and fee entitlements
are a separate accounting policy.

```sh
cargo test --locked -p cellscript --test finance_protocol signed_inventory_liquidity_and_extension_redemption_match_across_routes -- --nocapture
```

The VM fixtures execute both swaps and all five adjustment modes through
each deployment. They archive signed transactions and verifier evidence
under `target/finance-protocol-evidence/inventory-liquidity-{direct,child,receipt}`.
[Signed lifecycle fixture](../../../tests/support/finance_inventory_liquidity.rs)

## Version 2 returned deltas

The inventory controller has a separately selected version 2 deployment.
Its immutable configuration carries callback flags and separate result
permissions. A result permission requires its corresponding callback flag
at genesis. The inventory deployment supports the following four result
classes.

| Callback | Callback bit | Result bit | Asset and timing |
| --- | ---: | ---: | --- |
| Before swap | 6 | 10 | Sold asset. A charge reduces the budget available to the curve. A funded rebate credits the wallet separately. |
| After swap | 7 | 11 | Bought asset. A charge reduces the curve payout and a funded rebate increases it. |
| After adding stock | 3 | 12 | Inventory asset B. A separate extension posting accompanies the signed stock debit. |
| After removing stock | 5 | 13 | Inventory asset B. A separate extension posting accompanies the signed stock payout. |

Each result has an unsigned charge and rebate magnitude. At most one may
be nonzero. Every rebate spends a live extension reserve, and no return
permits a debit from another holder's Cell. An exact-input order applies
the signed minimum to the final bought amount. An exact-output order
specifies the final wallet credit after the bought-asset adjustment,
and its signed gross-input limit still applies to the sold asset.

The 96-byte entry contains the mode, amount, limit, initial charge and
rebate, after-swap charge and rebate, and the expected result hash after
the witness header. A stock adjustment uses its initial charge and rebate
for the applicable post-stock result and requires zero in both after-swap
fields. The pool, trader and extension authority bind identical entry
bytes. The version 2 receipt commits the complete entry, pool Type,
predecessor OutPoint and both book digests. The exact child returns the
same bounded result record, and the parent checks the ledger derived from
the actual Cells. The direct route supplies the same calculation in the
controller as an equivalence baseline.

The node lane includes both amount modes and directions, post-add and
post-remove results, a check-only pool and separately signed rejections
for each absent result permission. The check-only pool runs the same
curve with zero returns. Version 1 continues to use its 80-byte entry and
its existing charge and rebate flags.
[Inventory node commands](../../ckb-sdk-builder/README.md#inventory-return-delta-permissions)

## Version 3 shared inventory liquidity

Independent providers can hold and transfer fungible shares in a version 3
pool. A share entitles its holder to a fraction of unsold B and the two
accrued LP fee vaults. The curve keeps its A principal in the pool to back
redemption of every sold unit. Protocol fees and extension backing have
their own withdrawal rules.

Genesis issues 1,000 shares per unit of unsold B and sends 1,000 of those
shares to the irredeemable minimum Lock. During mint, a provider contributes
their fraction of each eligible balance, rounded up. During redemption, the
holder receives their fraction rounded down. Each fraction uses outstanding
supply immediately before settlement. The stock quote must be positive.
The provider signs the number of shares, the stock quantity and independent
A and aggregate B limits. The B limit includes any applicable extension
charge or rebate. A full burn returns the consumed share Cell's capacity to
the holder.

The 128-byte configuration appends outstanding supply to the version 2
configuration. Only a validated stock add or remove can change supply.
The 112-byte witness puts the share amount and A limit before the expected
result hash. Every route uses the same share Type, pool accounting,
return permissions and signed limits. The child and receipt carry the
curve and extension result. The controller separately checks the LP fee
postings and the share group against the transaction.
[Inventory share acceptance](../../ckb-sdk-builder/README.md#shared-inventory-liquidity)

## Deferred inventory rebates

The opt-in deferred controller can place a bought-asset rebate in a separate
funded Cell. It checks the signed swap limits on the liquid result and checks
the deferred amount against its own reserve and authorization. The trader can
subsequently redeem the Cell or cancel it together with the extension
authority. [Deferred rebate settlement](../deferred-rebate/README.md)

## Governed return permissions

The governed deployment pins a governor Lock and an upper bound on the
return-permission bitmap. The governor signs genesis and holds a distinct
Lock from the extension authority. A permission update consumes the live
book and its custody Cells, replaces the active bitmap, and advances the
book revision. Every balance, Script identity, custody capacity, curve
field, fee parameter, and adjustment cap is preserved. The governor funds
the network fee through a separate signed capacity input.

The existing 96-byte witness uses mode `30` for the update. Its
`specified` word carries the new bitmap and its `limit` word carries the
expected book revision. The charge, rebate, after-swap amounts and result
hash are zero. An update needs a changed bitmap within the pinned ceiling
and each enabled return bit needs its callback bit. Swap and liquidity
entries continue to check the live bitmap, actual backing and signed
economic limits using the existing return contracts.

Resource-only updates execute the same custody and governance rules in
both the exact-child and receipt Type deployments. The latter publishes a
receipt for a priced operation. Both quote the successor configuration
after the governor consumes the earlier book. [Pinned-node comparison](../../ckb-sdk-builder/README.md#governed-inventory-permissions)
