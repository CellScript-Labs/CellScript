# Native CKB pool retirement

Deploy the retirement pool Lock and its matching minimum-share Lock when
opening a new native CKB/token pool. Bind both builds to the same full
retirement owner Lock hash in `finance_retirement_authority`. Build the
minimum-share Lock first, then pin its CKB code hash in
`finance_deployment` before building the pool. The unbound owner value
fails closed. Pool genesis requires that owner to provide the ordinary
signed funding. The pool Type ID, its controller, both reserve Scripts
and the LP Type use the existing deployment and configuration formats.
Previously deployed pools retain their original minimum-share rules.

Holders redeem every public share through ordinary withdrawal. The
retirement owner can then sign two transactions.

| Operation | Inputs | Outputs |
| --- | --- | --- |
| Drain, witness mode 16 | Pool state, its two authentic sibling reserves, exactly 1,000 minimum shares, one to four plain owner funding Cells | Zero-balance state marker, all residual tokens under the owner's Lock, plain owner refund |
| Release, witness mode 17 | State marker, one to four plain owner funding Cells | Plain owner refund |

Both operations use the ordinary generated `verify` witness ABI. Supply
the owner Lock hash and the exact network fee in `a_max`. Set both base
indices and the remaining amount fields to zero. The network fee cap is
100,000,000 shannons per transaction. The owner funds the network fee
from plain CKB inputs. The drain pays the remaining native principal to
the owner and refunds the reserve and minimum-share Cell capacities
after funding the actual occupied capacity of the token payout. The state
marker keeps its original capacity. The release refunds that capacity
and deletes the original Type ID. A confirmed drain can be followed by a
release later using the still-live marker.

The reserve Lock and LP Type each require one authentic pool successor.
The marker lets those existing Scripts validate the drain and the full
LP supply delta. The release spends only the marker and owner funding.
The [atomic deployment](../native-pool-atomic-retirement/README.md)
uses dedicated reserve and LP entries that authorize retirement with
zero successors. Both deployments enforce the same redemption
threshold, custody identities, recipient, asset conservation and fee funding.

## Reproduce

```bash
cargo test --locked -p cellscript --test finance_protocol \
  native_pool_retirement_refunds_only_after_all_public_lp_is_redeemed -- --test-threads=1
```

The fixture compares the frozen Developer and Architect executables
against the signed complete-transaction CKB-VM run. It also checks that
the Architect independently verifies the exact frozen sources and that
the Developer build emits the executable without checker sidecars. The
transaction archive records execution cycles, fees, witnesses and
resolved inputs in `target/finance-protocol-evidence/native-pool-retirement`.

The pinned private-node fixture also submits both transitions, rolls
them back to their live predecessors, and reuses the same signed
transactions for re-inclusion.
[Paired node commands](../../ckb-sdk-builder/README.md#native-pool-retirement)
