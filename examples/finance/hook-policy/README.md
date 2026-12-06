# Check-only swap hooks

This package supplies the same before- and after-swap predicates to two CKB
deployments. The predicates bind the spent pool and successor at input and
output zero, the full pool Type Script hash, the unchanged pool Lock, and a
single revision increment. The before hook admits an increase of the A
reserve of at most one quarter of its prior balance. The after hook admits
a decrease of the B reserve of at most one tenth of its prior balance.
The existing pool, reserve and asset Scripts enforce the swap and custody.

The [child package](../hook-child/Cell.toml) provides two entry artifacts.
Each writes one `u64` through its inherited descriptor. The pool pins each
artifact's full CellDep data hash and requires both words to equal one.

The [receipt package](../hook-receipt/Cell.toml) runs both predicates in a
separate Type group. Its 150-byte Cell data binds the pool, spent OutPoint,
spent and successor data hashes, operation and permission tags, and both
result words. The pool requires that exact data hash and pins the receipt
Type code and pool argument. A signed wallet Lock controls reclamation of
the receipt's occupied capacity.

The [comparison fixture](../../../tests/support/finance_hook_comparison.rs)
builds the two pool Lock variants from the same pool source in temporary
frozen packages. Run it from the repository root.

```sh
cargo test --locked -p cellscript --test finance_protocol exact_child_and_receipt_hooks_enforce_the_same_signed_pool_swap -- --nocapture
```

The profile covers fixed-role A-for-B swaps and check-only return values.
The [persistent Hook profile](../hook-state/README.md) applies the same
predicates to transactions that also advance a Hook-owned Cell. Fee and
balance changes have separate admission requirements. [Hook issue](https://github.com/CellScript-Labs/CellScript/issues/69)
