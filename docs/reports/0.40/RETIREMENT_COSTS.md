# Cost of explicit retirement on the 0.40 fixtures

The 69 cycle ceilings below changed when single-action and policy workloads
began proving the absence of a successor. At fixed retirement semantics,
authoring-v18 uses 156 to 2,049 fewer cycles than the 0.40 compiler across
these fields. These samples say nothing about arbitrary contracts.

## Method

Run the growth and expanded measurements in [the cost corpus](../../../tests/cost_corpus.rs)
with the pinned toolchain, locked CKB dependencies, the same fixtures and
the same VM runner. Use three configurations.

1. **A** uses the unmodified 0.40 compiler and the original bare `consume`
   workload at `cdf0d830ce64d216ad3a611ae2c6e3ec23167516`.
2. **B** keeps that compiler. Substitute the [growth](../../../tests/support/cost_growth.rs)
   and [expanded](../../../tests/support/cost_expanded.rs) workload generators
   from `a23ecbea701912f5ff3fc896a1e675be0331d50b`. The only source changes
   declare `burn` and replace `consume before;` with
   `destroy_singleton_type(before);`. Run each generator independently and
   capture its emitted measurement rows before budget assertions. This is
   a measurement control. The older compiler exceeds the ELF ceilings on
   the changed workload, including 2,456 bytes against 2,048 for single-width-8.
3. **C** uses authoring-v18 and the same workload as B. Match the sample name
   and check equal source digests between B and C. Growth uses
   `source_content_hash` and expanded uses `source_sha256`. The current test
   must pass the full [cost regression contract](../../CELLSCRIPT_COST_REGRESSION.md).

For single-width-8, adding the absence proof on 0.40 costs 1,234 cycles.
With that same proof, the compiler changes save 189 cycles. The net increase
over bare consumption is 1,045 cycles. The previous change to the budget
alone could not distinguish these effects.

## Measurements in CKB-VM cycles

Each line covers a successful transaction maximum (`tx`) or its measured
Script group maximum (`group`). The proof column is B minus A. The compiler
column is C minus B. Old cap is the original 0.40 budget. The new cap is
the smaller of B and the previously reviewed branch budget. This tightens
19 limits and leaves the remaining 50 unchanged. No ELF, rejection, witness
or stack limit was relaxed for this comparison.

| Sample | Scope | Old cap | A | B | Proof | C | Compiler | New cap |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| single-width-8 | tx | 3600 | 3306 | 4540 | +1234 | 4351 | -189 | 4540 |
| policy-actions-1-width-8 | tx | 10200 | 9504 | 10744 | +1240 | 10556 | -188 | 10744 |
| policy-actions-2-width-8 | tx | 10500 | 9673 | 11099 | +1426 | 10786 | -313 | 11099 |
| policy-actions-4-width-8 | tx | 11100 | 9985 | 11781 | +1796 | 11220 | -561 | 11781 |
| single-width-32 | tx | 4800 | 4432 | 5666 | +1234 | 5477 | -189 | 5666 |
| policy-actions-1-width-32 | tx | 11800 | 10990 | 12230 | +1240 | 12042 | -188 | 12230 |
| policy-actions-2-width-32 | tx | 12100 | 11165 | 12591 | +1426 | 12278 | -313 | 12591 |
| policy-actions-4-width-32 | tx | 12600 | 11489 | 13285 | +1796 | 12724 | -561 | 13285 |
| single-width-128 | tx | 9200 | 8704 | 9938 | +1234 | 9749 | -189 | 9938 |
| policy-dense-1-width-8 | tx | 10726 | 10553 | 11793 | +1240 | 11605 | -188 | 11778 |
| policy-dense-1-width-8 | group | 10112 | 9939 | 11179 | +1240 | 11023 | -156 | 11179 |
| policy-dense-2-width-8 | tx | 11020 | 10722 | 12148 | +1426 | 11835 | -313 | 12133 |
| policy-dense-2-width-8 | group | 10406 | 10108 | 11534 | +1426 | 11253 | -281 | 11534 |
| policy-dense-4-width-8 | tx | 11610 | 11034 | 12830 | +1796 | 12269 | -561 | 12830 |
| policy-dense-4-width-8 | group | 10996 | 10420 | 12216 | +1796 | 11687 | -529 | 12216 |
| policy-dense-8-width-8 | tx | 12790 | 11658 | 14194 | +2536 | 13137 | -1057 | 14194 |
| policy-dense-8-width-8 | group | 12176 | 11044 | 13580 | +2536 | 12555 | -1025 | 13580 |
| policy-dense-1-width-32 | tx | 12206 | 12033 | 13273 | +1240 | 13085 | -188 | 13258 |
| policy-dense-1-width-32 | group | 11592 | 11419 | 12659 | +1240 | 12503 | -156 | 12659 |
| policy-dense-2-width-32 | tx | 12484 | 12208 | 13634 | +1426 | 13321 | -313 | 13597 |
| policy-dense-2-width-32 | group | 11870 | 11594 | 13020 | +1426 | 12739 | -281 | 13015 |
| policy-dense-4-width-32 | tx | 13042 | 12532 | 14328 | +1796 | 13767 | -561 | 14277 |
| policy-dense-4-width-32 | group | 12428 | 11918 | 13714 | +1796 | 13185 | -529 | 13695 |
| policy-dense-8-width-32 | tx | 14158 | 13180 | 15716 | +2536 | 14659 | -1057 | 15637 |
| policy-dense-8-width-32 | group | 13544 | 12566 | 15102 | +2536 | 14077 | -1025 | 15055 |
| policy-dense-16-width-32 | tx | 16390 | 14476 | 18492 | +4016 | 16443 | -2049 | 18357 |
| policy-dense-16-width-32 | group | 15776 | 13862 | 17878 | +4016 | 15861 | -2017 | 17775 |
| policy-dense-1-width-128 | tx | 17894 | 17721 | 18961 | +1240 | 18773 | -188 | 18946 |
| policy-dense-1-width-128 | group | 17280 | 17107 | 18347 | +1240 | 18191 | -156 | 18347 |
| policy-dense-2-width-128 | tx | 18172 | 17896 | 19322 | +1426 | 19009 | -313 | 19285 |
| policy-dense-2-width-128 | group | 17558 | 17282 | 18708 | +1426 | 18427 | -281 | 18703 |
| policy-dense-4-width-128 | tx | 18730 | 18220 | 20016 | +1796 | 19455 | -561 | 19965 |
| policy-dense-4-width-128 | group | 18116 | 17606 | 19402 | +1796 | 18873 | -529 | 19383 |
| policy-dense-8-width-128 | tx | 19846 | 18868 | 21404 | +2536 | 20347 | -1057 | 21325 |
| policy-dense-8-width-128 | group | 19232 | 18254 | 20790 | +2536 | 19765 | -1025 | 20743 |
| policy-dense-16-width-128 | tx | 22078 | 20164 | 24180 | +4016 | 22131 | -2049 | 24045 |
| policy-dense-16-width-128 | group | 21464 | 19550 | 23566 | +4016 | 21549 | -2017 | 23463 |
| policy-sparse-8-width-32 | tx | 14174 | 13196 | 15732 | +2536 | 14675 | -1057 | 15653 |
| policy-sparse-8-width-32 | group | 13560 | 12582 | 15118 | +2536 | 14093 | -1025 | 15071 |
| policy-high-8-width-32 | tx | 14382 | 13209 | 15745 | +2536 | 14689 | -1056 | 15745 |
| policy-high-8-width-32 | group | 13768 | 12595 | 15131 | +2536 | 14107 | -1024 | 15131 |
| records-1-first-matching-common | tx | 14255 | 13277 | 15813 | +2536 | 14756 | -1057 | 15734 |
| records-1-first-matching-common | group | 13641 | 12663 | 15199 | +2536 | 14174 | -1025 | 15152 |
| records-1-first-mixed-common | tx | 14678 | 13690 | 16226 | +2536 | 15170 | -1056 | 16158 |
| records-1-first-mixed-common | group | 14064 | 13076 | 15612 | +2536 | 14588 | -1024 | 15576 |
| records-2-first-matching-common | tx | 15554 | 14576 | 17112 | +2536 | 16055 | -1057 | 17033 |
| records-2-first-matching-common | group | 14940 | 13962 | 16498 | +2536 | 15473 | -1025 | 16451 |
| records-2-first-mixed-common | tx | 15977 | 14989 | 17525 | +2536 | 16469 | -1056 | 17457 |
| records-2-first-mixed-common | group | 15363 | 14375 | 16911 | +2536 | 15887 | -1024 | 16875 |
| records-2-last-matching-common | tx | 15554 | 14576 | 17112 | +2536 | 16055 | -1057 | 17033 |
| records-2-last-matching-common | group | 14940 | 13962 | 16498 | +2536 | 15473 | -1025 | 16451 |
| records-2-last-mixed-common | tx | 15977 | 14989 | 17525 | +2536 | 16469 | -1056 | 17457 |
| records-2-last-mixed-common | group | 15363 | 14375 | 16911 | +2536 | 15887 | -1024 | 16875 |
| records-4-first-matching-common | tx | 19268 | 18290 | 20826 | +2536 | 19769 | -1057 | 20747 |
| records-4-first-matching-common | group | 18654 | 17676 | 20212 | +2536 | 19187 | -1025 | 20165 |
| records-4-first-mixed-common | tx | 19691 | 18703 | 21239 | +2536 | 20183 | -1056 | 21171 |
| records-4-first-mixed-common | group | 19077 | 18089 | 20625 | +2536 | 19601 | -1024 | 20589 |
| records-4-last-matching-common | tx | 19268 | 18290 | 20826 | +2536 | 19769 | -1057 | 20747 |
| records-4-last-matching-common | group | 18654 | 17676 | 20212 | +2536 | 19187 | -1025 | 20165 |
| records-4-last-mixed-common | tx | 19691 | 18703 | 21239 | +2536 | 20183 | -1056 | 21171 |
| records-4-last-mixed-common | group | 19077 | 18089 | 20625 | +2536 | 19601 | -1024 | 20589 |
| records-8-first-matching-common | tx | 26696 | 25718 | 28254 | +2536 | 27197 | -1057 | 28175 |
| records-8-first-matching-common | group | 26082 | 25104 | 27640 | +2536 | 26615 | -1025 | 27593 |
| records-8-first-mixed-common | tx | 27119 | 26131 | 28667 | +2536 | 27611 | -1056 | 28599 |
| records-8-first-mixed-common | group | 26505 | 25517 | 28053 | +2536 | 27029 | -1024 | 28017 |
| records-8-last-matching-common | tx | 26696 | 25718 | 28254 | +2536 | 27197 | -1057 | 28175 |
| records-8-last-matching-common | group | 26082 | 25104 | 27640 | +2536 | 26615 | -1025 | 27593 |
| records-8-last-mixed-common | tx | 27119 | 26131 | 28667 | +2536 | 27611 | -1056 | 28599 |
| records-8-last-mixed-common | group | 26505 | 25517 | 28053 | +2536 | 27029 | -1024 | 28017 |
