# Atomic native CKB pool retirement

This deployment deletes the pool Type ID in the transaction that withdraws
the final reserves and burns the 1,000 minimum LP shares. All public LP
shares must already have been redeemed through ordinary withdrawal. The
pool controller shares the same custody, owner, payout and fee checks as
the [two-stage deployment](../native-pool-retirement/README.md).

Bind the full retirement owner Lock hash in
`finance_retirement_authority`. Build the following entries from
`finance_atomic_retirement_policy`, then pin their code hashes in
`finance_deployment` as the reserve, LP and minimum-share contracts.
Build this package's pool Lock after those pins.

| Contract | Exact entry selection |
| --- | --- |
| Reserve Lock | `--entry-lock verify_reserve` |
| LP Type | `--entry-action verify_lp` |
| Minimum-share Lock | `--entry-lock verify_minimum` |
| Atomic pool Lock | `--entry-lock verify` in this package |

The reserve Lock requires its actual pool predecessor and sibling
OutPoint. The LP Type reconciles the minimum-share burn against the
authentic retiring pool and permits ordinary transfer and supply
transitions through the existing validator. The minimum-share Lock
requires authenticated owner funding and the same pool and minimum-share
identities. The pool controller checks all inputs and refunds, including
the principal and both reserve deposits. The selected policy Cells use
separate code identities, so this deployment is chosen at genesis.

The existing generated witness ABI uses mode 18. Put the exact network
fee in `a_max` and use zero for both base indices and the other amount
fields. Inputs are the pool state, the two reserve siblings, the minimum
shares and one to four plain owner funding Cells. The outputs are the
residual token payout at its computed occupied capacity and the plain
owner refund. The refund includes the state deposit in the same
transaction. The fee cap remains 100,000,000 shannons per transaction.

```bash
cargo test --locked -p cellscript --test finance_protocol \
  native_pool_retirement_refunds_only_after_all_public_lp_is_redeemed -- --test-threads=1
```

The fixture uses the same initial reserves, LP redemption,
owner funding, accounting and rejection cases for both designs.
One layout assigns two funding fragments to the drain and one to the
release. The atomic layout spends all three funding fragments together.
The gross balance comparison removes the independently reported network
fees from both results.
[Paired private-node comparison](../../ckb-sdk-builder/README.md#native-pool-retirement)
