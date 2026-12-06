# Protocol fee custody and collection

An opted-in pool binds one ProtocolState Type to the full pool Type ID at
genesis. It fixes a separate beneficiary Lock and protocol share, and opens
two empty vault Cells for the pool's assets. The vault Lock binds both
inputs to the exact ProtocolState Type. The Type also checks that both spent
vaults are the original siblings of the spent ProtocolState OutPoint. This
excludes equal-looking deposits created outside the authorized transition.

The fee governor and the protocol beneficiary have separate authority.
The governor can update the FeeState rates. The beneficiary can collect
only the amounts in the two protocol vaults. Collection consumes the
ProtocolState, its two vault siblings and a funding input under the pinned
beneficiary Lock. It pays the beneficiary and recreates the state and vaults
with the exact remainders. A token vault retains its capacity. A native CKB
vault holds its occupied capacity plus the accrued principal in shannons.
The native payout holds its own occupied capacity plus the amount withdrawn.
The pool and its FeeState stay live at their original OutPoints.
[CKB capacity](https://docs.nervos.org/docs/tech-explanation/capacity)

## Fee split

For gross input `g`, the authenticated trading fee `r` in basis points and
protocol share `s` in basis points, compute `F = floor(g × r / 10,000)` and
`P = floor(F × s / 10,000)`. Pricing still uses the rational input
`g × (10,000 − r) / 10,000`. Actual settlement credits `g − P` to the sold
asset reserve and `P` to the corresponding protocol vault. The unsold
protocol vault is unchanged. LP holders retain the rest of the fee in the
pool reserve. A separate opt-in profile can settle extension adjustments
against its own vaults. [Extension treasury](../extension-fees/README.md)

The gross-input word is carried in a bounded `CSCUTv1` output-type field.
The Pool Lock checks it against the input calculated by the swap math. The
ProtocolState Type binds that witness, the pool predecessor and successor,
the FeeState successor and the spent ProtocolState in the receipt. This
ties the two independently checked amounts to the same gross input even
at integer rounding boundaries. The child and State Type rate routes use
the same fee split, vaults, beneficiary and collection rule.

The signed fixtures compile both deployment-specific Pool Locks and exercise
fixed-role wallet swaps and partial and final protocol collection. The token
fixture also exercises rounding dust and funds a backed claim with a collected
token output. The mixed CKB/token fixture uses the same pool to deposit
liquidity and redeem LP shares, first partially and then in full. These wallet
liquidity entries require zero fee-quote fields and preserve the live FeeState
and ProtocolState. A subsequent swap uses the actual pool successor and the
continuing FeeState.

To build the same named Pool Lock and its checked code dependencies for a
selected chain and pair of authority Locks, use the offline deployment
example. [Deployment command](../../ckb-sdk-builder/README.md#build-a-governed-fee-deployment)

```sh
cargo test --locked -p cellscript --test finance_protocol protocol_vault_accrual_and_collection_match_in_both_hook_routes -- --nocapture
cargo test --locked -p cellscript --test finance_protocol native_fee_vault_and_liquidity_match_in_both_hook_routes -- --nocapture
```
