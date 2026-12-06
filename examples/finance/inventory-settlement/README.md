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
