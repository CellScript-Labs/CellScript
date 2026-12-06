# Check-only pool lifecycle hooks

This profile applies ten check-only callbacks to the fixed-role
constant-product pool. Both deployments use the same predicates and the
same persistent `HookState`. The callback selectors are unsigned words.
Zero represents a rejected or unrecognized callback.

| Pool operation | Before | After |
| --- | ---: | ---: |
| Initialize | 1 | 2 |
| Add liquidity | 3 | 4 |
| Remove liquidity | 5 | 6 |
| Swap | 7 | 8 |
| Donate | 9 | 10 |

The before predicates bound additions and swap inputs to one quarter of the
relevant reserve, removals to one quarter of the prior LP supply, and
donations to one eighth of each reserve. The after predicates check the
expected direction of settlement, preserve LP supply for swaps and
donations, and bound swap outputs to one tenth of the bought reserve.
Initialization checks its bootstrap and the unchanged initial state.

The pool binds the required selectors to the operation in its signed
`CSARGv1` entry witness. Genesis consumes the bootstrap at input one.
Continuations consume the pool at input zero. The pool successor is output
zero, and the Hook Cell is the final output and, on continuation, the final
input. The Hook Type admits exactly one Cell in its output group.

The approval hash includes the complete Pool Type hash, the original pool
input OutPoint, spent and successor data hashes, the exact mode, the
check-only permission tag, and the two selectors in order. The transition
hash also includes the authentic spent Hook OutPoint and data hash. At
genesis the state stores the initialization approval and starts its counter
at one. Both profiles hold the same 80-byte state layout.

The child entries return their respective selectors through the exact
hash-bound IPC adapter. The Pool Lock requires both words. Both state Type
entries share the same lifecycle checks. The Type route evaluates both
callbacks in that group and uses the pinned Type as evidence to the Pool
Lock. Each path checks the logical before and after order against the same
transaction. [Child package](../hook-child/Cell.toml) · [State Type package](../hook-state/Cell.toml)

The pool's `verify_lifecycle` entry admits a signed donation that transfers
wallet assets into the existing reserves and keeps LP supply unchanged. Its
reserve lineage, owner checks and wallet refund logic come from the same
pool policy as the other operations. The ordinary `verify` entry retains its
existing mode boundary.

```sh
cargo test --locked -p cellscript --test finance_protocol all_check_only_lifecycle_phases_execute_in_both_deployments -- --nocapture
```
