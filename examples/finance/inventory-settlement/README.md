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

The scoped deployment covers trades with both signature roles present.
LP deposit and withdrawal, vault withdrawal and permission changes remain
outside this deployment's accepted operations.
[Signed fixture](../../../tests/support/finance_inventory_settlement.rs)
