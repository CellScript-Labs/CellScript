# Transaction context reads on 0.40

The [context read rules](../../CELLSCRIPT_BYTE_ACCESS.md#reusing-transaction-reads) apply to one Script invocation. A complete scan can seed later reads, and disjoint live ranges can share storage. A hit still requires the full source coordinate and the right field. Short reads, missing Type Scripts and early exits retain their own behavior.

## Cache placement across helpers

The [Unique Cell control](https://github.com/CellScript-Labs/cellscript-unique-cell/blob/fc054c19fcc06bb7a20bb93357d32a4cd2eae070/tests/support/controls.rs)
keeps an output scan and a checked argument reader in separate functions
when inlining is disabled. Scalar slot reuse placed the cache at byte 112
of the entry frame. The independent lifetime check reserved through byte
144 using the source local IDs and rejected that layout with V2420.

The [frame allocator](../../../src/codegen/frame.rs) keeps reused slots
and moves the shared cache past the reserved extent when needed. A scalar
forwarder can still use a smaller extent when the checker validates its
machine instructions. Leaf scans keep their compact frames.
The [regression](../../../tests/artifact_checker/cache_forwarders.rs)
checks the generated cache address with and without retained calls.

## Session Lock

The [pinned experiment](https://github.com/CellScript-Labs/cellscript-session-kit/blob/b577beb0d234cfa0d0e244eb2791fecfddb86fe6/docs/CONTEXT_READS.md) kept the guest inputs, group selection and invocation weights fixed across compiler variants. Rust and CellScript matched all 12,893 numeric exits, with 4,105 accepts and 8,788 refusals. One additional invocation faulted in both guests on VM 0 and has no numeric result. The totals include repeated invocations. Stack and touched memory are observed maxima.

| Guest | Cycles | Instructions | ECALLs including exit | Stack bytes | Touched bytes | ELF bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust | 203,671,738 | 45,100,099 | 190,883 | 1,328 | 24,576 | 9,432 |
| CellScript 246a0694 | 436,857,269 | 126,619,548 | 300,222 | 4,224 | 24,576 | 12,648 |
| CellScript 7934bf2c | 262,616,484 | 49,731,763 | 259,842 | 4,160 | 24,576 | 11,232 |
| CellScript 43aa64ee | 250,804,287 | 49,362,435 | 236,433 | 2,864 | 20,480 | 11,112 |

From 7934bf2c to 43aa64ee, stack reuse saved 1,296 bytes. Its isolated build added 176 cycles over the corpus. Retaining two transaction input Lock hashes during complete counts then removed 23,409 ECALLs. Source tag decoding, the four-way probe and the shared hash hit path lowered the remaining call costs. The final build used fewer cycles and less stack on every numeric invocation. Instruction counts increased on 836 invocations. The [31 fixed Data2 cases](https://github.com/CellScript-Labs/cellscript-session-kit/blob/b577beb0d234cfa0d0e244eb2791fecfddb86fe6/docs/CONTEXT_READS.md#fixed-data2-paths) are a separate sample.

The [v17 compiler](https://github.com/CellScript-Labs/CellScript/commit/106d7db048a29f4fc21eb4892d10a48f91855975) reproduced the [measured Lock ELF](https://github.com/CellScript-Labs/cellscript-session-kit/blob/b577beb0d234cfa0d0e244eb2791fecfddb86fe6/docs/compiler.json) byte for byte. That is a build check. The runtime measurements above belong to the pinned experiment.

## Authoring v17 acceptance

At [1cc0aca7](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873),
all twenty repositories reproduced the ELF digests in their
`research/checked-v17/entries.json` manifests for
[79fe860d](https://github.com/CellScript-Labs/CellScript/commit/79fe860d2e20c35b7e73a71800fe5347e59f8f39).
Each run used the source at the corresponding `translation.rev` and
the repository's `check.mjs` with Node 22 and TypeScript 5.9.3.
Each assurance mode covered 69 entries, 727,984 ELF bytes, 2,789 proof
records, 480 passing SDK tests and 348 conditional skips. The
[signed receipt replay](TRANSLATION_REPLAY.md) lists the driver and
application revisions for each project.

For [Session Kit](https://github.com/CellScript-Labs/cellscript-session-kit/tree/1649c49656134f1368a9a23fb8143ebdb151a049)
the existing profile runner executed the rebuilt Lock and the reference
Lock on 11,650 distinct fixture and group pairs. Weighting repeated
invocations reproduced all 12,893 numeric outcomes and the entire
[profile](https://github.com/CellScript-Labs/cellscript-session-kit/blob/1649c49656134f1368a9a23fb8143ebdb151a049/docs/profile.json)
byte for byte. The single VM 0 fault remains outside these totals.
The CellScript measurements equal the `43aa64ee` row above. This run
used the saved corpus and invocation counts.

## Checks across twenty independent repositories

Each repository link selects the exact source revision. Both columns use the v17 compiler. **Frozen** selects the source snapshot in `research/authoring-v16/source`. **Current** selects the corresponding path from the root of the linked repository. These source sets contain different programs. Their size difference does not measure a compiler optimization.

| Revision | Entries | Frozen proof records | Current proof records | Frozen ELF bytes | Current ELF bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| [bitcoin-spv](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/tree/a389f970d56a076127aaf1ab061a7ea03dc6573d) | 3 | 44 | 75 | 10,640 | 11,120 |
| [cells-contracts](https://github.com/CellScript-Labs/cellscript-cells-contracts/tree/74e07e06def21652cf6b5f15e9d9cd1640cda2ab) | 4 | 392 | 398 | 86,176 | 86,672 |
| [cobuild](https://github.com/CellScript-Labs/cellscript-cobuild/tree/f05da4edf804043b8933e25e6003d0f89897dc82) | 7 | 177 | 178 | 60,168 | 60,520 |
| [combine-lock](https://github.com/CellScript-Labs/cellscript-combine-lock/tree/285d5112ae32198d803533a72af2aed60a9a7cf6) | 1 | 46 | 46 | 16,824 | 16,824 |
| [did-contracts](https://github.com/CellScript-Labs/cellscript-did-contracts/tree/ef18c7c10f04d24971a30049100329cfede780b8) | 2 | 114 | 115 | 30,520 | 30,488 |
| [fiber](https://github.com/CellScript-Labs/cellscript-fiber/tree/95f629195304db0caff17f3e6408495e23f009e1) | 5 | 259 | 351 | 133,848 | 133,832 |
| [force-bridge-eth](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/718b24059e8a8d6b15838e8245d575f2b9fab4f9) | 6 | 194 | 200 | 74,880 | 75,496 |
| [ickb](https://github.com/CellScript-Labs/cellscript-ickb/tree/e992113b6d6c00d066a458a60093f9b1205da9ad) | 3 | 153 | 182 | 53,936 | 56,720 |
| [mldsa-falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/4a75a9d143ae10a8df18dab0f8c02bb2dfa5f22e) | 9 | 187 | 251 | 45,824 | 49,336 |
| [nervina-dex](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/30eba53485693df53a2ea2576c902558b9edf2b2) | 3 | 66 | 88 | 14,672 | 14,776 |
| [nft-scripts](https://github.com/CellScript-Labs/cellscript-nft-scripts/tree/f0696b69788be6017bc127ef956ac816e58e995d) | 3 | 259 | 247 | 44,464 | 42,512 |
| [nostr-binding](https://github.com/CellScript-Labs/cellscript-nostr-binding/tree/24def77ec9c6d5b407d5b5d1ef9b6b794b0438fa) | 2 | 36 | 36 | 7,416 | 7,416 |
| [perun](https://github.com/CellScript-Labs/cellscript-perun/tree/d3a7f4ee532d2a0c0a6b19f769b5cc75532b82dc) | 2 | 26 | 32 | 4,648 | 4,928 |
| [proxy-locks](https://github.com/CellScript-Labs/cellscript-proxy-locks/tree/378f76ca4dce4bc298a589b45a79a63360f10a7e) | 8 | 93 | 93 | 22,504 | 22,360 |
| [quantum-resistant-lock](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/6f62247aa734f5bb07b0a7ba8618973921e332d1) | 2 | 28 | 41 | 7,504 | 8,552 |
| [rgbpp](https://github.com/CellScript-Labs/cellscript-rgbpp/tree/c75455b6c05e928df7e6ea7462fe5833da6a088b) | 2 | 50 | 57 | 9,480 | 9,480 |
| [session-kit](https://github.com/CellScript-Labs/cellscript-session-kit/tree/b577beb0d234cfa0d0e244eb2791fecfddb86fe6) | 1 | 57 | 87 | 10,720 | 11,112 |
| [spore](https://github.com/CellScript-Labs/cellscript-spore/tree/ad560a5eeb8663a24db280c5b1094aaebbf65aac) | 3 | 180 | 252 | 62,960 | 64,272 |
| [time-scripts](https://github.com/CellScript-Labs/cellscript-time-scripts/tree/6078bcb43a7b4e7da35f2e10cb1733270b3890a5) | 2 | 45 | 41 | 8,744 | 8,928 |
| [unique-cell](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/fc054c19fcc06bb7a20bb93357d32a4cd2eae070) | 1 | 19 | 19 | 12,944 | 12,640 |
| Total per mode | 69 | 2,425 | 2,789 | 718,872 | 727,984 |

On the frozen inputs, 43aa64ee and 106d7db0 produced identical ELF bytes, EffectFacts, ordered ProofPlans and runtime access inventories for every entry. The source snapshot name identifies a directory. The current compiler requires its own grammar, package locks and metadata. The current programs include the [wallet CPC policy](https://github.com/CellScript-Labs/cellscript-cobuild/tree/f05da4edf804043b8933e25e6003d0f89897dc82/research/branch-review/policy) and both Spore actions in one file.

## Reproduction

1. Build the pinned compiler with `cargo build --locked -p cellscript --bin cellc`. Check out each linked revision separately. Read the path, entry kind and name from `research/authoring-v16/entries.json`.
2. Run each entry from the frozen root and from the repository root. In the latter pass select `src/spore.cell` for `apply_spore` and `research/branch-review/policy` for CPC. The original signing-stages experiment uses its own historical pin. Keep all action and Lock names fixed.
3. Compile each entry with `--target riscv64-elf --target-profile ckb`, the matching `--entry-action` or `--entry-lock` and each of `--artifact-assurance compiled` and `--artifact-assurance independent`. Run `cellc verify-artifact` with the same assurance, `--expect-target-profile ckb --deny-fail-closed --verify-sources`. Require zero strict findings and a checked record count equal to the plan length. Compare SHA-256 of the entire ELF and compare the selected effects, runtime accesses and ordered proof records after sorting JSON object keys.
4. Generate TypeScript builders with `cellc gen-builder --target typescript --metadata` and separate output directories. Check the manifest artifact hash, verified bundle binding and selected entry accesses against the corresponding metadata. Run `npm test` in each builder with TypeScript 5.9.3.

In each mode, generated SDK tests passed 480 checks with 348 conditional skips on frozen inputs and 480 with 348 skips on current inputs. No SDK test failed. The counts cover artifact and SDK checks. Signed execution, deployment identity and protocol equivalence require separate evidence from each project.
