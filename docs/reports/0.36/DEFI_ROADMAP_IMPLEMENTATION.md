# CKB-native DeFi roadmap implementation record

This record tracks the work against the published roadmap from compiler
foundations through financial protocols and developer tools. The starting
point is CellScript `0.36` at `1f4652965`. Protocol rules live in ordinary
CellScript packages. Exact on-chain Script groups own custody and state
transitions. Builders supply witnesses and transaction data for those groups
to check. [Published roadmap](https://talk.nervos.org/t/cellscript-roadmap-expanding-the-frontier-of-ckb-native-defi/10936)

## Existing implementation and acceptance evidence

| Roadmap item | Evidence on the starting revision |
| --- | --- |
| #9, ProtocolBundle | Artifact-only multi-Script construction and checking are documented. [ProtocolBundle](../../CELLSCRIPT_PROTOCOL_BUNDLE.md) |
| #28, compatible-open handles | The bounded interface, deployment and runtime policy has admission and mutation coverage. [Open participant contract](../../CELLSCRIPT_OPEN_PARTICIPANTS_PLAN.md) |
| #29, open cross-Script roles | The runtime-selected participant plan identifies the authorizing and verifying Script groups. [Open participant contract](../../CELLSCRIPT_OPEN_PARTICIPANTS_PLAN.md) |
| #47, bounded local collections | Allocation-backed values and bounded collection operations have CKB-VM and machine-checker tests. [Runtime admission](../../CELLSCRIPT_BOUNDED_RUNTIME_ADMISSION.md) · [VM suite](../../../tests/allocated_runtime.rs) |
| #48, nested dynamic ABI | Bounded canonical decoding and generated codecs have dedicated suites. [Nested runtime](../../../tests/bounded_nested.rs) · [Builder codec](../../../tests/nested_builder.rs) |
| #49, heterogeneous selection | Exact roles, correspondence, nested records and business-layout fixtures have VM coverage. [Selection contract](../../CELLSCRIPT_BOUNDED_CELL_SELECTION.md) · [Transaction suite](../../../tests/selection_bundle.rs) |
| #52, custody and LP supply | Actual reserve, asset and LP Scripts execute in pool lifecycle and correctly signed rejection cases. [Finance profile](../../CELLSCRIPT_FINANCE_PROFILE.md) |
| #53, authenticated arithmetic | Checked arithmetic and independently modelled integer rounding execute in VM fixtures. [Math suite](../../../tests/finance_math.rs) |
| #54, constant-product AMM and LP lifecycle | Bounded creation, swaps, deposit and redemption have VM and pinned-node results. [Finance profile](../../CELLSCRIPT_FINANCE_PROFILE.md) |
| #55, independent pool construction | Two admitted profiles have local reproduction evidence. The maintainer made outside reproduction optional. [Branch decision](../../../BRANCHES.md#035--bounded-finance-development) · [Reproduction procedure](../../CELLSCRIPT_FINANCE_REPRODUCTION.md) |
| #56, escrow orders | Partial fills, final fills and cancellation have executable custody and rounding checks. [Order suite](../../../tests/finance_orders.rs) |
| #57, order-to-pool settlement | The case suite binds the pool and order peers and verifies final payments and refunds. [Settlement package](../../../examples/finance/settlement/README.md) |
| #58, allocations and routing | Shared payment allocation and pure two-pool routing have separate local evidence. [Allocation suite](../../../tests/finance_allocations.rs) · [Route package](../../../examples/finance/route/README.md) |
| #59, stale-state recovery and contention | The recovery protocol records local stale-state cases, costs and failed timing observations. [Recovery](../../CELLSCRIPT_FINANCE_RECOVERY.md) · [Resource record](../../CELLSCRIPT_FINANCE_RESOURCES.md) |
| #60, bounded acceptance and reproducibility | The public update records 282 archived transaction replays and 60 committed local-node transactions. The existing finance profile retains independent review and final acceptance dispositions. [Roadmap milestone update](https://talk.nervos.org/t/cellscript-roadmap-expanding-the-frontier-of-ckb-native-defi/10936/6) · [Finance profile](../../CELLSCRIPT_FINANCE_PROFILE.md) |

## Protocol and SDK implementation status

| Issue | Executable evidence and remaining work |
| --- | --- |
| [#61](https://github.com/CellScript-Labs/CellScript/issues/61) | The [pool and client](../../../examples/finance/concentrated-pool/README.md) implement a canonical key, origin-bound permissionless genesis and reserve custody. Two independent pools using one ELF pass complete VM genesis and idle donations. The client checks live candidates and fee, spacing and capacity. Node and wider acceptance remain pending. |
| [#62](https://github.com/CellScript-Labs/CellScript/issues/62) | The [math package](../../../examples/finance/concentrated-math/README.md) implements an admitted tick and price domain, range funding and one-step swap calculations. The independent model, generated TypeScript witness codec and native verifier agree on 8,516 VM executions. Pool integration belongs to #61 and #63–#65. |
| [#63](https://github.com/CellScript-Labs/CellScript/issues/63) | The [sparse tick index](../../../examples/finance/concentrated-tick-index/README.md) checks exact leaf updates and complete forward and reverse nearest-boundary proofs in CKB-VM. The position and swap paths must bind these proofs to the spent pool state and its successor. |
| [#64](https://github.com/CellScript-Labs/CellScript/issues/64) | The [off-chain position client](../../../examples/finance_client/concentrated_positions.rs) quotes principal, donation inventory, crossing fee growth and per-position accrual. A BigInt model checks 1,028 accrual vectors. The existing pool verifier admits genesis and idle donation. Owner-bound position lifecycle and fee settlement still need an authorized transaction integration. |
| [#65](https://github.com/CellScript-Labs/CellScript/issues/65) | The [off-chain swap client](../../../examples/finance_client/concentrated_swaps.rs) quotes across pages in both directions and amount modes. It reproduces the independent tick and accepted step vectors, checks user amount limits and reports liquidity, reserve and fee deltas. Complete swaps against live pool and reserve Cells still need an authorized transaction integration. |
| [#66](https://github.com/CellScript-Labs/CellScript/issues/66) | The [client batch ledger](../../../examples/finance_client/settlement_batch.rs) replays ordered constant-product swaps, liquidity changes and donations, scoped by owner, asset and pool. The independent model checks repeated operations and intermediate wallet balances. Existing signed two-pool route fixtures reconcile their actual Cell outputs with the batch quote in both amount modes. General batch enforcement against live Cells and the concentrated-pool integration remain open. |
| [#67](https://github.com/CellScript-Labs/CellScript/issues/67) | Backed claim issuance, transfer and redemption with reserve segregation and duplicate-spend rejection. |
| [#68](https://github.com/CellScript-Labs/CellScript/issues/68) | Native CKB swaps that bind tradable capacity, occupied storage, refunds and fees independently. |
| [#69](https://github.com/CellScript-Labs/CellScript/issues/69) | Independent extension execution with a result bound to the specific operation, its position in the plan and its permissions. |
| [#70](https://github.com/CellScript-Labs/CellScript/issues/70) | Separate LP, protocol and extension fee liabilities across dynamic fee changes and complete settlement. |
| [#71](https://github.com/CellScript-Labs/CellScript/issues/71) | Permissioned balance adjustments and an independently checked alternative pricing curve with complete asset settlement. |
| [#72](https://github.com/CellScript-Labs/CellScript/issues/72) | Chain- or Script-authenticated time semantics, including stale and expired transaction rejection at the applicable boundary. |
| [#73](https://github.com/CellScript-Labs/CellScript/issues/73) | The [client history](../../../examples/finance_client/price_history.rs) computes time-weighted price, tick and active liquidity. The independent model checks 820 irregular windows. Typed results carry the supplied snapshot and sample provenance, and report stale or incomplete coverage. Committed history, chain time and the external consumer remain open. |
| [#74](https://github.com/CellScript-Labs/CellScript/issues/74) | Position lifecycle, ownership transfer, collection and non-custodial subscriptions exercised through the SDK and on-chain validation. |
| [#75](https://github.com/CellScript-Labs/CellScript/issues/75) | Bounded command plans and authorized liquidity migration, with complete signing, execution and settlement evidence. |
| [#76](https://github.com/CellScript-Labs/CellScript/issues/76) | Signed intents, bounded authority, nonce consumption and revocation with replay and scope-mutation coverage. |
| [#77](https://github.com/CellScript-Labs/CellScript/issues/77) | Authenticated indexing, extension-aware quotes and route discovery that reproduce the proposed transition using exact deployed identities. |

## Compiler, grammar and package tooling findings

| Area | Observed in protocol packages | Proposed change |
| --- | --- | --- |
| Numeric conversions | The compiler rejects `i32 as u64`, `u64 as i32` and even bounded `u128 as u64`. A negative `i32` constant written as `-4096` also fails. Tick math uses a checked offset index and preserves wide values. | Add business-neutral checked conversions and consistent signed constant lowering. Define constant and runtime behavior together, including unsigned overflow and signed extrema. |
| Aggregate return ABI | Direct payload enum returns of 17, 33 and 66 bytes exceed the 16-byte limit. Wrapping the wide enum in a record still produced `E2102` in the linked quote probe. Ordinary records with an explicit acceptance flag pass production compilation. | Bind payload-bearing sum results using the fixed-result producer and consumer contracts. Cover cross-package layout identity, return-slot byte checking and independent rejection. |
| Grammar | The numeric factor table using integer `match` patterns was rejected. Exponentiation by squaring is shorter and covers the same admitted tick domain. Boundary checks use `require` in the action and ordinary result values in the library. | The current quote library has no dependency on new grammar. Revisit literal patterns only if a later numeric dispatch site provides a concrete use case. |
| Package tooling | A `cellc fmt` invocation naming a single standalone fixture rewrote 25 additional tracked fixtures in its parent directory. The application dependency lock and frozen build succeeded independently. | Give explicit file arguments exact-file formatting semantics or an explicit file-only mode. Preserve package-wide formatting for a selected package and keep dependency sources outside the write scope. |
| Package identity tooling | `gen-builder --lockfile Cell.lock` rejected the dependency lock from a successful frozen build because the lock had no `[package.build]` and its source digest differed from the entry artifact's digest. Generation from checked metadata produced matching TypeScript and native witness bytes. | Report which lock identity the flag expects and distinguish closure verification from artifact build identity. Add a CLI regression for the common path from a frozen package build to a generated SDK. |

| Transaction views | The 536-byte candidate state exceeded the 512-byte fixed-view limit. A deployment digest reduced the state to 472 bytes. The typed view also accepts a narrower aggregate field surface than ordinary fixed records, so the key prefix uses flat fields. | Evaluate read-only projections of externally stored fixed records. Require byte-layout and checker agreement before allowing larger or nested projections. |
| Typed temporal access | The compiler warns on `ckb::input_since_at(source::input(0))` and suggests a field projection. For this untyped source selector the field projection fails because the selected operand is a `u64`. The pool needs the complete raw global `CellInput` even when the first Cell has no Type or data. | Provide a schema-free typed input metadata view or refine the warning by receiver type. Compare raw bytes to the CKB Molecule encoding for arbitrary input and group indices. |
| Hash interfaces | `hash_blake2b_packed` adds a CellScript type-domain header. The CKB origin and deployment key use the raw `ckb::hash_data_packed` interface. A production probe using `hash_pair` in this linked package returned checker `V2420` for a compression-helper write without private stack provenance. | Document the byte domains together. Isolate the pair-helper checker case and add independent compiler/checker parity coverage if the rejection persists in a minimal fixture. |

| Tagged Type-policy calls | A fixed-group `policy-witness-v1` probe rejected the linked tick validator with `E2101`. Its helper takes a fixed tick record and the call graph includes wide values. The ordinary single-entry action with the same validator passes production verification and VM tests. | Extend bounded policy call admission to checked fixed aggregate and wide arguments. Prove the same call ABI and byte bindings in both independent verification modes. |
| Variable proof payloads | A direct witness enum carrying a 14-hash proof passes production verification with a 449-byte fixed slot, including its empty variant. A `BoundedList` probe could not use length or indexing outside its lifecycle use, and a nested record rejected an array of hashes as a fixed field. | Exercise bounded variable-count fixed records through a general read-only witness interface. Specify canonical short/empty encoding, field and index bounds, and generated codec parity. |

Each observation comes from a source or execution probe. It is independent of
the unresolved protocol items above.
