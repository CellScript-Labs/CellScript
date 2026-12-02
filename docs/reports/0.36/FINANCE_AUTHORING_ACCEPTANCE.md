# Finance authoring review for issues #108 and #113

The reviewed finance source is [commit
`b84c2d71c`](https://github.com/CellScript-Labs/CellScript/commit/b84c2d71c903fdda7dd94580c7940343de05dec1)
on `0.36`.
The [tested compiler snapshot](https://github.com/CellScript-Labs/CellScript/commit/da86cc8b1b2622ca3c87b5570216c734974c1db8)
has the same finance source. The review covers the bounded example packages
and their existing operation modes.

## #108 Pool direction

The [published Pool implementation](https://github.com/CellScript-Labs/CellScript/blob/b84c2d71c903fdda7dd94580c7940343de05dec1/examples/finance/pool/src/main.cell#L520-L550)
selects `sold` and `bought` before calling `verify_swap_leg` once. The Pool
Lock checks the reserve transition and chooses floor rounding for exact input
or ceiling rounding for exact output. The spending application owns its user
limits and the asset Type groups check conservation.

The [published comparison](../../CELLSCRIPT_FINANCE_MATH_CHOICES.md#selecting-the-two-swapside-records-before-the-call)
uses one matched signed exact-input transaction and compares the two call sites
at `30b64357e` with the single call at `b84c2d71c`.

| Measurement | Two call sites | One call site |
| --- | ---: | ---: |
| Pool ELF bytes | 116,584 | 116,576 |
| Complete signed transaction cycles | 3,045,500 | 3,030,610 |
| Witness bytes | 321 | 321 |
| Serialized transaction bytes | 2,595 | 2,595 |

The measured fixture used 14,890 fewer cycles. Nine parameter descriptors,
Pool entry payload bytes and the Cell-data codec matched. Rebuilding changed
Script identities tied to the ELF and the complete transaction was signed
again. The counts in [the issue](https://github.com/CellScript-Labs/CellScript/issues/108)
refer to an earlier comparison with a different baseline.

The [wide-record VM regression](../../../tests/grammar_contract.rs) checks
that both fields can be read after either branch selects a record. The
[reverse swap test](../../../tests/support/finance_pool_boundaries.rs) checks
the signed exact-input and exact-output cases against the current application.

## #113 Custody and settlement vocabulary

The source change labels eight calls. Order labels three escrow checks,
Allocation labels two, Route labels two Pool peer checks and Settlement labels
one peer check. Route and Settlement also name four fixed intent and authorizer
input positions. The [source diff](https://github.com/CellScript-Labs/CellScript/commit/b84c2d71c903fdda7dd94580c7940343de05dec1)
shows the positional forms and their replacements.

| Area | Readability decision | Rule owner |
| --- | --- | --- |
| Order and Allocation escrow expectations | Use `index`, `order`, `controller`, `asset` and `amount` consistently at call sites. Declare the checks with each application. | Each executing Order or Allocation Lock resolves its expected role. |
| Reserve and Escrow | Read the participant and disposition rules separately. A Reserve's continuing path requires its successor. Escrow also admits a terminal disposition. | The Reserve and Escrow Locks own their respective lifecycle checks. |
| Route and Settlement roles | Name the role coordinates and label the peer identities and controllers. Keep the typed input and output views visible. | Each intent Lock binds the actual peers and its own user flows. |
| Amounts and capacity | Leave floor and ceiling quotes at the Pool, cumulative entitlement at Order and shared credit accounting at Allocation. Keep refund destinations and capacity visible in each applicable branch. | Pool, Order, Allocation and the applicable spending Locks. |

The [Route asset scans](../../../examples/finance/route/src/main.cell) and
[Settlement asset scans](../../../examples/finance/settlement/src/main.cell)
both match the owner's full Lock hash and the asset's full Type hash. An
empty match yields zero. Both admit fixed 16-byte amounts with the same
per-Cell maximum. Route returns its out-of-range marker immediately.
Settlement adds the amount reader's result to the running total and
continues scanning. Their callers also apply different end-state rules.
The different stopping behavior matters to resource and failure-stage
evidence. A common asset-scan helper has no demonstrated advantage here.

The capacity sums have matching traversal and arithmetic. Those few lines
keep the actual source direction visible on each side. Pulling them into a
shared package would add a package call and require a new artifact and
resource comparison for a small readability change. This review adopts the
labels and coordinate names already present in the source.

The [named-role fixture](../../../tests/syntax_combo/seeds/named-role-verification.cell)
provides a fixed-binding control. The
[`cell_roles` contract](../../CELLSCRIPT_BOUNDED_CELL_SELECTION.md#experimental-named-verification-catalog)
admits fixed identities and declared input/output cardinalities. Route and
Settlement obtain their concrete Lock and Type identities from each bound
intent and check transaction-wide totals for those identities. The named-role
control applies to its declared fixed identities.

## Reproduction

```sh
cargo test --locked -p cellscript --test grammar_contract --test finance_math --test finance_protocol --test finance_orders --test finance_allocations
```

All 44 tests passed across these owners, including the BigInt comparison,
both signed reverse swap modes, the Route and Settlement operations and the
shared Allocation payment. The finance owners generate new local VM evidence.
The manual [resource acceptance](../../CELLSCRIPT_FINANCE_RESOURCES.md#explicit-commands)
replayed the fresh archives and passed all 164 selected cases across 11
namespaces against both frozen limits files. This covers the selected local VM,
size and fee ceilings. The #108 before/after measurement is the published
matched run. The #113 scan review keeps the published package source and its
existing wire contracts.
