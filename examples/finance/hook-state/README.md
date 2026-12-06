# Persistent check-only swap hooks

The pool creates one 80-byte `HookState` Cell at genesis. Its Type args are
the complete pool Type Script hash. The state Type independently derives the
native Type ID creation preimage from the first transaction input and the
pool's output index. The initial Pool and Hook revisions and the transcript
start at zero. The pool Lock pins the exact state Type and the `hold` Lock.
Those code identities are part of the immutable pool deployment, alongside
the two callback hashes in the child deployment.

The Type enforces one input and one output for every state update. They keep
the same Type, Lock and capacity. An update accompanies the pool input and
successor at index zero and reads the same `CSARGv1` input-type witness as
the pool Lock. This profile subscribes to mode 1, the fixed-role exact-input
A-for-B swap. An operation outside that subscription can advance the pool
revision while the Hook Cell stays live.

Both deployments increment the Hook counter by one, record the actual pool
successor revision and replace the transcript. The new transcript hashes the
commitment version, the spent Hook OutPoint and data hash, and the canonical
swap approval hash from the [shared hook package](../hook-policy/README.md).
The approval hash covers the pool Type, the spent pool OutPoint, both pool
data hashes, the operation and permission tags, and the before and after
result words.

In `child_owner`, the state Type validates the state transition and the pool
Lock requires the two exact child results. In `receipt_owner`, the state
Type validates the same transition and both predicates itself. The pool Lock
requires that exact Type group to participate at the prescribed input and
output positions. The `hold` Lock leaves state admission to the Type, and
the co-spent pool runs its ordinary authorization and settlement predicates.

The [fixture](../../../tests/support/finance_hook_comparison.rs) builds the
pool variants and the selected Type and Lock entries as frozen packages.
Run the complete signed transaction comparison from the repository root.

```sh
cargo test --locked -p cellscript --test finance_protocol persistent_state_is_authentic_under_both_hook_execution_paths -- --nocapture
```
