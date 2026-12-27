# Abstraction measurements on 0.42

[Decision and acceptance](ABSTRACTION_ACCEPTANCE.md) · [Report format](../../CELLSCRIPT_ABSTRACTION_REVIEW.md) · [Fixture inventory](../../../tests/fixtures/cost_corpus/abstractions.json)

The initial implementation is `ba48cfcb0b96034bb8c3b2f1c9ceb7447e70ea48`.
The [qualification pin](ABSTRACTION_ACCEPTANCE.md#qualification) updates
version-bound fixtures, the business inventory digest and the native
lock hover fallback for WASM builds.
Use [bfaddfe2](https://github.com/CellScript-Labs/CellScript/commit/bfaddfe2a1e696ebca5a1a021dd8d658ff23d7c2)
as the same-edition control. Both use authoring v18. Each of the 136
companion rows matches the control instrumented with the same observer
and the bounded trial below. All differences between forms in these tables
therefore existed **before** the reporting change. Historical controls
retain their own source and compiler pins.

## Counting rules

A successful transaction includes all groups. A failed transaction has
no measured total. Its number below comes from replay of the named group.
Never add the replays of a failed transaction to infer a total. The
[runner](../../../tests/support/abstraction_evidence.rs) reconciles the
ordinary verifier with a scheduler and a stepped trace. Each companion
group used one VM. Text, ELF, frame and single-VM call-chain bound are
static. Instructions, peak guest stack, touched guest pages, probes and
cycles are observations. A page count excludes host RSS. Capacity uses the
actual output and data length in the fixture. Witness payload bytes are
included in transaction bytes. Keep separate the corpus in-block size
and the order builder's packed length.

The [CKB description of Script groups](https://docs.nervos.org/docs/tech-explanation/script-group-exe)
explains why one input can participate in both a Lock and a Type group.
[Occupied capacity](https://docs.nervos.org/docs/tech-explanation/capacity)
and assigned capacity answer different questions. Redeploying a different
ELF can change a dependency and a code hash. Only the linked comparisons
rebind those fields for comparison. The paired builders must produce
identical signed bytes.

## Successors

The [paired tests](../../../tests/authoring_replace.rs) compare input,
output and witness roles, ordered reads, checks, effects, access coordinates
and typed operands including the recipient. The rollover pair has identical
2,224 B ELFs and transactions. With input 7, output 8 takes 8,003 group
and 8,585 transaction cycles. Outputs 7 and 9 each fail with exit 3 after
3,007 group cycles. The largest frame is 5,376 B. The peak is 8,928 B.
The [settlement control](../../../tests/zero_cost_abstractions/semantics.rs)
has identical ELF and 1,320 B text, zero calls to the three helpers, exits
`0, 5, 5, 0, 49, 49` and 4,815 and 4,819 successful transaction cycles.

| Transfer input, output, recipient | Exit | Explicit group | Relation group |
| --- | ---: | ---: | ---: |
| 7, 7, correct | 0 | 7634 | 7618 |
| 0, 0, correct | 5 | 3618 | 3612 |
| 7, 8, correct | 3 | 3691 | 3685 |
| 7, 7, wrong | 3 | 4262 | 4256 |
| 0, 8, wrong | 5 | 3618 | 3612 |
| 7, 8, wrong | 3 | 3691 | 3685 |

The relation checks the positive amount first. When both amount and
recipient are wrong, the group stops at the amount check. Both later
failures share exit 3, so inspect operands and control flow as well as the
code. Successful transactions use 8,216 and 8,200 cycles respectively.
The relation fits 9,500 cycles and uses 2,648 B ELF and 8,848 B peak,
against 2,672 B and 8,864 B. Both frames peak at 5,392 B. The new
`revision` field stays at 41. Setting it to 42 fails. Changing which
field increments keeps the feature names and fails the intended 7 → 8
case. A crossed source operand fails resource conservation. These checks
do not grant spending authority or define a business identifier.

## Two live results

The [linked fixtures](../../../tests/zero_cost_abstractions/sum_results.rs)
vary the producer's public type. The consumer holds one return across
`quote(0)`. Read the four paths in order as empty and populated successes,
then populated and empty with the wrong expectation. Both failures exit
5. Deltas subtract flat in the same mode, on the same path. The last
column counts observed transfers into retained result buffers. No
transfer is expected when both calls disappear.

### Standard policy

| Bytes and form | Success tx | Rejection group | Δ cycles by path | ELF / text B | Peak B | Returns |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 17 flat | 5258 / 5486 | 4878 / 4650 | 0 / 0 / 0 / 0 | 2384 / 1708 | 5776 | 2 |
| 17 direct | 4424 / 4818 | 4210 / 3816 | -834 / -668 / -668 / -834 | 2480 / 1784 | 5792 | 0 |
| 17 wrapped | 5823 / 6220 | 5612 / 5215 | +565 / +734 / +734 / +565 | 2480 / 1868 | 5952 | 2 |
| 33 flat | 6418 / 6838 | 6230 / 5810 | 0 / 0 / 0 / 0 | 2416 / 1708 | 5904 | 2 |
| 33 direct | 4824 / 5598 | 4990 / 4216 | -1594 / -1240 / -1240 / -1594 | 2496 / 1800 | 5920 | 0 |
| 33 wrapped | 7373 / 8150 | 7542 / 6765 | +955 / +1312 / +1312 / +955 | 2496 / 1876 | 6144 | 2 |
| 66 flat | 8814 / 9630 | 9022 / 8206 | 0 / 0 / 0 / 0 | 2496 / 1708 | 6192 | 2 |
| 66 direct | 5658 / 7213 | 6605 / 5050 | -3156 / -2417 / -2417 / -3156 | 2536 / 1840 | 6192 | 0 |
| 66 wrapped | 10578 / 12136 | 11528 / 9970 | +1764 / +2506 / +2506 / +1764 | 2536 / 1896 | 6544 | 2 |

### Internal diagnostic with optimizations disabled

| Bytes and form | Success tx | Rejection group | Δ cycles by path | ELF / text B | Peak B | Returns |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 17 flat | 5315 / 5548 | 4940 / 4707 | 0 / 0 / 0 / 0 | 2512 / 1796 | 5776 | 2 |
| 17 direct | 4548 / 4942 | 4334 / 3940 | -767 / -606 / -606 / -767 | 2480 / 1836 | 5760 | 2 |
| 17 wrapped | 5920 / 6314 | 5706 / 5312 | +605 / +766 / +766 / +605 | 2608 / 2012 | 5952 | 2 |
| 33 flat | 6475 / 6900 | 6292 / 5867 | 0 / 0 / 0 / 0 | 2544 / 1796 | 5904 | 2 |
| 33 direct | 4946 / 5720 | 5112 / 4338 | -1529 / -1180 / -1180 / -1529 | 2496 / 1844 | 5856 | 2 |
| 33 wrapped | 7470 / 8244 | 7636 / 6862 | +995 / +1344 / +1344 / +995 | 2624 / 2020 | 6144 | 2 |
| 66 flat | 8871 / 9692 | 9084 / 8263 | 0 / 0 / 0 / 0 | 2624 / 1796 | 6192 | 2 |
| 66 direct | 5775 / 7330 | 6722 / 5167 | -3096 / -2362 / -2362 / -3096 | 2536 / 1864 | 6064 | 2 |
| 66 wrapped | 10675 / 12230 | 11622 / 10067 | +1804 / +2538 / +2538 / +1804 | 2792 / 2040 | 6544 | 2 |

Each transaction occupies 384 B including 44 B of witness. The largest
individual frame is 5,376 B. For the populated 17 B case, each form
touches 16,384 B of guest pages. The flat code Cell occupies
249,000,000,000 shannons and each alternative occupies 258,600,000,000.
The test compares exact bytes of a retained result at receive and checks
the first buffer again at the second receive. Empty values have an
inactive zero payload. The populated byte string starts with tag 1 and
ends in `z`. Width and tag are checked against the nominal layout.
Erased local results have no required physical return buffer.

### Attribution and trial

For the populated 17 B standard case, 1,278 / 930 / 1,627 instructions
execute in flat / direct / wrapped order. Load counts are 196 / 138 / 252
and store counts are 170 / 122 / 238. All three make the same four ecalls.
The two retained forms use pointer slots 16 and 24 and zero outgoing
stack bytes. The flat caller puts its two results at offsets 128 and 152
in 224 B. The wrapped caller uses 192 and 216 in 336 B. The first
result survives the second in both cases.

| Disjoint cycle bucket | Flat | Wrapped | Difference |
| --- | ---: | ---: | ---: |
| Caller | 100 | 132 | 32 |
| Provider | 100 | 139 | 39 |
| Shared fixed-width copy routine | 1455 | 2086 | 631 |
| Return setup and receive | 14 | 14 | 0 |
| Return copy sites, excluding the shared routine | 20 | 20 | 0 |
| Entry wrapper including syscalls | 2262 | 2262 | 0 |
| Unmapped | 505 | 505 | 0 |
| Scheduler and loading | 448 | 480 | 32 |
| Type group | 4904 | 5638 | 734 |

The common Lock adds 582 on success. The copy routine serves several
sites. Charging all 631 extra cycles to the final return instruction
would be incorrect. The direct path erases two calls but still executes
copies. A wider frame can coexist with a smaller dynamic instruction count.

The [isolated patch](../../../tests/fixtures/cost_corpus/wrapper_inlining.diff)
gives two sites returning a single enum field up to 16 duplicated IR
steps instead of the ordinary 8. The type, ownership, effect and
control-flow checks stay in place. The standard wrapped path still
returns twice for every width. The [control-flow planner](../../../src/ir/helper_inlining/control_flow.rs)
admits a restricted set of destinations. Increasing the step budget alone
cannot expand the set of admitted instructions. The result only falsifies
a benefit from this threshold change on these cases.

To reproduce from a checkout containing the two pins, use a fresh
directory and the pinned SDK at `../ckb-sdk-rust`. The local clone keeps
experimental changes separate and gives the provenance reader its own
Git index. The restored files add observation and test support only.
The second run changes just seven lines in `src/ir/helper_inlining.rs`.

```sh
set -e
lab="$PWD/target/rfc042/qualified-trial"
mkdir -p "$lab"
ln -s "$(realpath ../ckb-sdk-rust)" "$lab/ckb-sdk-rust"
git clone --quiet --local --no-hardlinks --no-checkout . "$lab/compiler"
cd "$lab/compiler"
git switch --detach bfaddfe2
git restore --source=50a3e57e --staged --worktree -- \
  src/lib.rs src/abstraction_review.rs src/abstraction_review \
  tests/fixtures/cost_corpus/abstractions.json tests/fixtures/cost_corpus/wrapper_inlining.diff \
  tests/support/abstraction_evidence.rs tests/support/memory_observer.rs \
  tests/abstraction_review.rs tests/authoring_replace.rs tests/zero_cost_abstractions/sum_results.rs
git diff --cached --stat
for stage in control trial; do
  if test "$stage" = trial; then
    git apply --unidiff-zero tests/fixtures/cost_corpus/wrapper_inlining.diff
  fi
  git diff --check HEAD
  export CELLSCRIPT_ABSTRACTION_REPORT_DIR="$lab/$stage"
  cargo test --locked -p cellscript --test zero_cost_abstractions sum_results -- --test-threads=1
  cargo test --locked -p cellscript --test abstraction_review --test authoring_replace -- --test-threads=1
done
```

Both runs passed 21 tests each. The source digest for the tracked
changes, computed by [the provenance reader](../../../tests/support/cost_provenance.rs)
on the trimmed diff against HEAD, was
`78b9a63f6091a744e7bd247b04631ccad34e3440d7508fb86ea93a06ee2395ee`
before and
`02507b4f8e371f1496a9bf4f6a5fdb691e79719ab8e43ee6974ba8dbeb542723`
after. These experimental trees intentionally have local edits. Only
the clean gate runs supply admission evidence. Compare the 136 rows
in file order `quotes`, `results`, `rollover`, `scans`, `transfer`.
SHA-256 of the concatenated row array serialized with Node 22
`JSON.stringify` is
`9ebd6158cc4124e27bf6ff3d4326f2aa62dbad70e7026e3d2ced59c09c1f9dc9`
for both runs and the implementation. The patch SHA-256 is
`f1c26810dd4c9d8fb86305501b29abedac30b6e0e53d0962eb4b897bdc03ac4b`.
An unreachable private wrapper also leaves the 1,552 B control ELF and
5,408 B peak unchanged. No threshold or ABI change ships on this branch.

## Concentrated liquidity

The first five rows are successful transactions. Valid zero liquidity
is distinct from a rejected quote. The last four change one expectation
of the first row and report the failing group at exit 5. Wrong amounts
use a high bit at position 96. A status mismatch and a value mismatch
exercise different paths.

| Tick, amount or changed expectation | Std flat | Std enum | Δ | Diag flat | Diag enum | Δ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0, 0 | 18483 | 18433 | -50 | 20006 | 19931 | -75 |
| 4096, 1 | 16386 | 16336 | -50 | 17374 | 17299 | -75 |
| 8192, 1000000000001 | 8980 | 8757 | -223 | 10227 | 9975 | -252 |
| 8193, 0 | 15968 | 15748 | -220 | 16882 | 16635 | -247 |
| max, max | 6471 | 6078 | -393 | 7106 | 6682 | -424 |
| Wrong price status | 17617 | 17781 | +164 | 19135 | 19277 | +142 |
| Wrong price value | 17866 | 17813 | -53 | 19389 | 19311 | -78 |
| Wrong liquidity status | 17630 | 17797 | +167 | 19148 | 19293 | +145 |
| Wrong liquidity value | 17871 | 17821 | -50 | 19394 | 19319 | -75 |

Standard flat and enum use 5,568 / 5,432 B ELF, 4,960 / 4,992 B text
and 6,704 / 6,656 B peak respectively. The diagnostic ELF sizes are
6,512 / 6,480 B and maximum observed stacks 6,416 / 6,400 B. All rows
use 426 B including 86 B witness. On the first standard success the
enum saves 12 caller and 38 copy cycles. With the wrong price status it
costs 3 extra caller cycles and 161 extra copy cycles. Neither standard
path uses a retained quote return buffer. The explicit predicate can
short-circuit a payload comparison. The shared routine's aggregate
cannot identify each source expression. Keep the declared business
representation.

## Bounds and cardinality

In the [scan sweep](../../../tests/abstraction_review.rs), `N` selects
one of three 1,528 B ELFs. All report the same 132-cycle IR estimate.
Each row for `N = 16` runs one fixed ELF. Zero group inputs use an output
Type group and a separate funding input. All other input counts are
explicit in the transaction. A zero or short final element occurs at
index 15. Excess is detected at index 16.

| N / case | Exit | Probes | Last segment | Type group | Tx cycles | Tx B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1/one | 0 | 2 | 1054 | 3657 | 4239 | 198 |
| 4/one | 0 | 2 | 1054 | 3657 | 4239 | 198 |
| 16/one | 0 | 2 | 1054 | 3657 | 4239 | 198 |
| 16/empty | 0 | 1 | 1054 | 1381 | 1963 | 340 |
| 16/four | 0 | 5 | 1054 | 10485 | 11067 | 354 |
| 16/full | 0 | 17 | 1054 | 37797 | 38379 | 978 |
| 16/zero-first | 5 | 1 | 2745 | 3072 | — | 978 |
| 16/zero-last | 5 | 16 | 2745 | 37212 | — | 978 |
| 16/short-last | 4 | 16 | 1029 | 35496 | — | 978 |
| 16/excess | 21 | 17 | 1022 | 37765 | — | 1030 |

For every row, 281 scheduler/loading cycles plus 46 pre-probe cycles,
2,276 for each interval between probe starts and the last segment equal
the group total. These are measurements on this fixture. Only the logical
probe count has the `N + 1` bound. The static call chain and observed
peak are both 7,168 B. At one input, raising the bound alone costs zero
cycles here. The original `group-bound-16` row remains within 1,856 B ELF,
41,100 successful transaction cycles, 5,376 B maximum frame and zero
witness bytes. The observed frame and witness equal their limits.

The original width-32 policy sweep keeps a 137 B witness and 4,192 B
maximum frame for all selections. Rejection columns show group cycles
at exit 5. The validator checks all 30 selections and outcomes.

| Actions | First tx | Last tx | First reject | Last reject | ELF B |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 12042 | 12042 | 10363 | 10363 | 3808 |
| 2 | 12274 | 12278 | 10595 | 10599 | 4704 |
| 4 | 12712 | 12724 | 11033 | 11045 | 6456 |
| 8 | 13588 | 13616 | 11909 | 11937 | 9960 |

## Wire and collection controls

The [Batch Wire controls](../0.40/BATCH_WIRE.md) measure isolated reads.
Run `cargo test --locked -p cellscript --test finance_concentrated_pool finance_batch_wire -- --nocapture --test-threads=1`.
All 19 tests passed on both pins. Each cell below gives the finance
reader, the selected projection and the decoded path in cycles.

| Record | v17 standard | v17 diagnostic | Candidate standard | Candidate diagnostic |
| --- | ---: | ---: | ---: | ---: |
| Ordered, 96 B | 7210 / 2863 / 2917 | 7358 / 7274 / 8706 | 7178 / 2831 / 2885 | 7325 / 7241 / 8674 |
| Multi, 104 B | 7321 / 2974 / 3033 | 7491 / 7407 / 8841 | 7288 / 2941 / 3000 | 7459 / 7375 / 8808 |

Ordered projection uses 650 instructions and 1,808 B peak against
2,683 instructions and 2,336 B. Multi uses 696 and 1,840 B against
2,729 and 2,368 B. Both standard projections save 4,347 cycles.
The full diagnostic decode is more expensive than the finance reader.
Keep the selected end check, actual group coordinate, window owner and
first failing read. Tests include a missing high word, a late failure,
a different physical witness and a protocol error sharing a signed exit.

The [helper tests](../../../tests/zero_cost_abstractions/semantics.rs)
run the ordinary policy and internal controls isolating inlining,
dead code and all optimizations. They check resolved calls and exits.
Standard measurements against handwritten code match for a scoped
collection loan (8,052 B text, 8,681 cycles on both successes), conditional
loan (4,684 B, 5,956 / 4,527 cycles), iteration (7,152 B, 11,025 / 5,799)
and private arena with loan (4,540 B, 6,097 / 6,097). Keep the bounds,
loan lifetime and iteration order. The [older four-lane study](../0.36/ZERO_COST_ABSTRACTION_EVIDENCE.md)
includes other loops with residual costs. These controls do not extend
erasure to arbitrary collections.

## Historical pins

The [v17 baseline](https://github.com/CellScript-Labs/CellScript/commit/8accde3445c5aab2b23d61087d78952afb9b4795)
uses 0.33.0-alpha.2 and the original linked tests. Its populated
17 / 33 / 66 B flat results cost 5,550 / 6,902 / 9,694 cycles.
Direct costs 5,353 / 6,517 / 8,924 and wrapped 6,754 / 9,068 / 13,847.
The real quote in the five-success order above measured as follows.

| Mode | Flat | Direct |
| --- | --- | --- |
| Standard | 18548, 16451, 9045, 16033, 6536 | 18968, 16871, 9292, 16283, 6613 |
| Diagnostic | 20071, 17439, 10292, 16947, 7171 | 20451, 17819, 10495, 17155, 7202 |

The standard direct version added 420 / 420 / 247 / 250 / 77 cycles,
120 ELF bytes and 16 B peak. [Selected-arm projection](https://github.com/CellScript-Labs/CellScript/commit/ac2c48db)
already precedes the v18 control. The intervening compiler and source
changes prevent assigning the cross-version delta to one pass.

The [Nervina driver](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/6184c4cc5134c4950974abaaa3f529d608230866/research/native-quantity-v17)
at `b6cbf49a0b373e8ba456c7d795afbe568fd09426` reproduces 35 cases per
form and 14 accepts. The original Boolean, flat and tagged versions take
225,110 / 237,359 / 225,061 cycles in aggregate. Selecting the v18
control and then the candidate CLI in copies of that driver leaves the
host harness pinned. Both v18 runs give 223,990 / 236,239 / 223,906
cycles, 36,114 / 40,007 / 36,121 instructions, 215 ecalls each and
5,584 / 6,336 / 5,576 ELF bytes. Boolean and tagged both use a 1,808 B
frame, 3,152 B peak and 12,288 B touched. Flat uses 2,416 B, 3,760 B and
16,384 B. The fully inlined tagged path did not reproduce a +48 B frame.
The seven extra instructions preclude an unconditional dominance claim.

For Force Bridge, run each pinned `research/checked-bytes-v17/replay.sh`
with the CellScript and SDK repositories, its upstream pin and its
reference artifacts. The [initial overlay](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/c5749299027740f39345ac10af18dd1f324dbb57/research/checked-bytes-v17)
uses `1cc0aca72963cfc32ae3f50d6d7341f0986e9873`. All eight harness tests
passed but its cost gate exited 1, recording 309 coordinate increases
across series and cases. The [revised overlay](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/565bc685a34027bdb69127c5aacd279d39fdaa22/research/checked-bytes-v17)
at `b6cbf49a` exited 0. These are two separate controls. The failed
overlay stays rejected. Neither result prices the whole protocol on 0.42.

## Local multi-Script transaction

The [four-artifact fixture](../../../tests/business_corpus.rs) has two
Lock and three Type groups. The Lock groups select input 0 and inputs
1 / 2 / 3. The Type groups select inputs 1 / 2, 3 and 0 respectively.
Their successful costs in that order are 1,862 + 2,107 + 17,789 +
14,844 + 2,910 = 39,512. The 1,423 B transaction includes 321 B of
witnesses and outputs occupy 32,800,000,000 shannons.

| Mutation | Affected group, by input | Exit | Group cycles |
| --- | --- | ---: | ---: |
| Authorization credential | Lock 0 | 5 | 1839 |
| Token amount | Type 0 | 5 | 2896 |
| Order amount | Type 1 / 2 | 3 | 11547 |
| Policy state | Type 3 | 3 | 13748 |
| Dependency | Type 1 / 2 | 5 | 4775 |

Each of the five mutations retains the other four independent
observations. All five transaction totals are unavailable.

## Signed partial fill

The [ordinary builder](../../../examples/ckb-sdk-builder/examples/finance_node/order.rs)
and [Recipe](../../../examples/ckb-sdk-builder/examples/finance_node/order_recipe.rs)
each require four explicit input and six explicit output assignments.
The Recipe adds two entry bindings, three dependency edges and a root
over four children. It repeats the concrete Cell choice, payment, payout
order, change and lock identities. These are ten assignments in each
builder, with no measured reduction in manual bindings. The benefit
is checking the composed layout and comparing the transaction. The
application still chooses live inputs, fees, keys and acceptable terms.

| Enforcer | Members in the first fill | Checked outcome | Cycles |
| --- | --- | --- | ---: |
| Order Lock | Input 0 | Terms, state transition and required maker credit | 202571 |
| Wallet Lock | Inputs 2 and 3 | Funding and payment authorization, changed witness 2 | 1630438 |
| Escrow Lock | Input 1 | Release under the order controller | 34996 |
| Sold asset Type | Input 1, outputs 1 and 2 | Remaining escrow and purchased asset | 14659 |
| Payment asset Type | Input 3, outputs 3 and 4 | Maker payment and payment change conservation | 14605 |
| Type ID | Input 0, output 0 | Identity of successor state | 1000000 |

The independent [ledger](../../../crates/cellscript-tools/src/finance_assurance/solvency/ordinary_recipe.rs)
also checks purchased asset, signer, maker, change and the exact funded
outputs. The application selects output 5 for capacity change. In the
first fill one unit sold leaves nine. The maker receives four for three
due, with a donation of one. The next fill owes two. A separate order
sells three for seven. In each mode the same ordinary and Recipe
transactions sign to identical bytes. The first packed hash is
`0x1206cacf64b0889e9c0df6b54e151c29fc0a8fc09693e508d82f1aae8cee0355`.

The first six-group sum is 2,897,269. The next two sums are 2,910,378
and 2,928,822. Each [group replay](../../../examples/ckb-sdk-builder/examples/finance_node/order_review.rs)
uses the signed transaction and resolved Cells. The node supplies the
matching total. Each transaction includes 11 dependencies and 305 B of
witness in 2,587 packed bytes. The existing limits are 6,000,000 cycles,
512 B of witness and 4,096 packed bytes. Outputs occupy 119,500,000,000
of 1,299,900,000,000 assigned shannons. Each fee is 100,000,000 shannons.

The bootstrap transaction deploys eight programs and funds wallets. Its
320,746 packed bytes include 9,520 witness bytes and three dependencies.
The template funding Lock costs 537 cycles. This is a combined fixture
cost. In [deployment order](../../../examples/ckb-sdk-builder/examples/finance_node/protocol.rs),
the asset, escrow and order data lengths are 3,936, 12,128 and 60,096 B.
The three occupied capacities are 399,700,000,000, 1,218,900,000,000 and
6,015,700,000,000 shannons. The deployment assigns another
100,000,000,000 to each. Reconstruct from each code output and data in
the first packed transaction. Later settlement and allocation deployments
are separate.

| First fill mutation | Rejecting layer | Result |
| --- | --- | --- |
| Remove payment output and data | Local order Lock | 5 in 124592 cycles |
| Change recipient | Local order Lock | 47 in 193011 cycles |
| Pay one unit | Local order Lock | 5 in 194191 cycles |
| Keep signature after redirecting payment | Local wallet Lock | -31 in 1630148 cycles |
| Reuse exclusive input | Builder preflight | Duplicate outpoint |
| Underfund an output | Builder preflight | Occupied capacity exceeds assignment |
| Competing cancellation after fill | [Live Cell resolution](../../../tests/finance_orders.rs) | Individually valid on the original inputs, spent after the winner |

The first six are local controls. The competing cancellation uses the
scenario ledger. The [resolved scheduler cases](../../../tests/cli/packages.rs)
allow shared reads and disjoint transactions, identify input and
application conflicts and keep an unresolved case serial. Future
liquidity, funding availability and network admission remain external.

## Host and planner cost

The host comparison used the initial implementation before the editor
fix. The rebuilt CLI reproduced the bound-16 text and JSON output byte
for byte. The timing sample used Linux x86-64, Ryzen 9 7950X3D, 32 logical CPUs,
64,910,720 KiB RAM, CPU 14 affinity, Rust 1.97.1, unoptimized native
dev binaries without debug info and independent artifact assurance.
One-minute system load was 18.16 at start and 19.16 at end. One warmup
pair preceded 20 alternating rounds. The values describe this shared
machine. Do not infer a speedup from small differences.

| Operation | Baseline ms median / p95 | Candidate ms median / p95 | Baseline RSS KiB median / p95 | Candidate RSS KiB median / p95 |
| --- | ---: | ---: | ---: | ---: |
| Cold artifact build | 222.34 / 289.76 | 216.29 / 272.51 | 92264 / 93300 | 89628 / 90028 |
| Warm artifact build | 175.12 / 226.06 | 171.38 / 190.17 | 85452 / 86208 | 84306 / 84756 |
| Independent verification with sources | 92.95 / 106.03 | 92.73 / 109.00 | 83350 / 83924 | 82416 / 83720 |
| Ordinary JSON profile | 145.30 / 161.63 | 141.54 / 153.22 | 91668 / 92752 | 89354 / 89792 |
| JSON abstraction report | Unavailable | 327.55 / 348.01 | Unavailable | 92274 / 92456 |

Use the [bound-16 file](../../CELLSCRIPT_ABSTRACTION_REVIEW.md#attach-a-local-observation)
in a fresh directory with identical input and output locations per
binary across rounds. Move `.cell` aside before each cold build. Run
`cellc scan.cell --target riscv64-elf --target-profile ckb --artifact-assurance independent -o scan.elf`
twice, then `cellc verify-artifact scan.elf --verify-sources --artifact-assurance independent`,
`cellc profile scan.cell --target riscv64-elf --json` and, on the candidate,
`cellc profile scan.cell --abstractions --json`. Time each child from
before fork through `wait4` with a monotonic clock. Use child maximum
RSS, the mean of the middle two samples and nearest-rank p95. Compare
the two ELFs, metadata, maps, lowering and legacy JSON in every round.
They matched. Metadata used 110,837 B, the lowering 64,094 B and map
7,323 B. The ordinary and review JSON outputs used 7,898 and 42,079 B.
The optional inlining control adds host work. Keep it opt-in.

The signed builder's planner measures only composition and comparison
of five actions. SDK signing includes receipt work. Each cell below
lists three partial fills in ledger order. Times include different
host load, funding and signing inputs across fills. They are raw samples,
with no latency or independent codec-time guarantee.

| Compiler and assurance | Planner µs | SDK signing and receipt ms |
| --- | --- | --- |
| Baseline compiled | 396.330, 458.849, 530.705 | 21.414, 20.652, 19.518 |
| Baseline independent | 597.462, 543.399, 613.552 | 21.257, 21.677, 29.572 |
| Candidate compiled | 392.122, 499.797, 402.041 | 16.610, 19.104, 17.570 |
| Candidate independent | 538.529, 519.964, 469.479 | 32.229, 52.281, 24.287 |
| Inventory refresh compiled | 606.939, 602.791, 537.558 | 24.434, 30.347, 24.115 |
| Inventory refresh independent | 447.688, 561.503, 526.407 | 30.590, 19.656, 25.345 |
| Fixture refresh compiled | 394.855, 427.216, 410.325 | 16.110, 17.640, 17.769 |
| Fixture refresh independent | 714.240, 602.909, 403.913 | 30.472, 17.212, 18.300 |
| Qualification compiled | 427.078, 607.640, 4244.778 | 24.082, 33.942, 42.261 |
| Qualification independent | 545.427, 548.582, 638.945 | 18.173, 28.631, 35.813 |

Both baseline lanes used the same instrumented application with the
baseline compiler. The first three candidate pairs used identical
application binaries at `ba48cfcb`, `d2130ec2` and `50a3e57e`. The
qualification pair used fresh binaries at `b0232e24`. The last compiled
fill took 4.245 ms for planning. That observation remains in the table.
There are too few like-for-like samples to attribute this outlier.
Planner instrumentation lies outside the signed transaction. The first
attempt with different application binaries across modes failed the
identity check and is excluded. The three packed hashes, assigned and
occupied output capacities, sizes and cycles repeated across accepted
pairs. The real local node and filesystem work are separate from the
isolated host experiment.

## Unrelated applications

Replay the [20 source and driver pins](../../../tests/support/translation/translations.json)
with [the driver](../../../tests/support/translation/translate.mjs).
Each v17 application at `1cc0aca7` matched its recorded ELF, byte count,
effects, selectors, proof inventory and test counts. All 69 v17 ELF
identities differ from the current v18 baseline. Of those, 33 also
differ in length. The total rose from 727,984 to 757,928 B. This is the
pre-existing version transition. Keep old deployment hashes separate.
The driver updates only exact compiler requirements in temporary v18
copies and resolves their locks. It records the original graph pins.
No business source edits are needed.

For the same-edition comparison, use a fresh `work` location, preserve
it as `baseline` and recreate `work` at the identical path. Source
locations can affect metadata. `CHECKOUT` holds the 20 repositories named
`cellscript-<project>`. `BASE` and `CANDIDATE` refer to native `cellc`
executables. Use Node 22.23.2 and TypeScript 5.9.3.

```sh
out="$PWD/target/translation-042"
node tests/support/translation/translate.mjs "$BASE" "$CHECKOUT" "$out/work"
mv "$out/work" "$out/baseline"
node tests/support/translation/translate.mjs "$CANDIDATE" "$CHECKOUT" "$out/work"
CELLSCRIPT_TRANSLATION_BASE="$out/baseline" CELLSCRIPT_TRANSLATION_CANDIDATE="$out/work" \
  cargo test --locked -p cellscript --test translation_replay -- --ignored --test-threads=1
```

The [comparison](../../../tests/translation_replay.rs) passed for 39
actions and 30 Locks. All 69 ELFs are byte-identical across modes and
revisions. Locks, interfaces, entry contracts, proof records, effects,
selectors, frames and SDK manifests agree across the two v18 revisions
within each mode. A separate recursive comparison found identical bytes
in all 1,242 generated SDK files and in the independent lowering and map
sidecars. Per mode there are 2,789 proof plans, 480 SDK passes, 348
declared skips and zero failures. Skips provide no execution evidence.

The isolated empty-witness group probes gave six successes and 63
nonzero exits. Exact exit, cycles, observed stack and touched guest pages
matched on every pair. Group cycles ranged from 593 to 30,492. Peak
stack ranged from 16 to 7,600 B and pages from 8,192 to 69,632 B.
The probes test compatibility on one input per executable. They do not
recreate valid applications, wallet signatures or node receipts.
Repeating the probe on the qualification checkout reproduced the
original `vm.json` SHA-256 of
`2028a3fe8e434a7681ea352e98ef8c291e645a7252d942fbdc1a9a8fc62e88b8`.
