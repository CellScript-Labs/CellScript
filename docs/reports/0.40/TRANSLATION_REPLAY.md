# Grand Translation signed receipt replay

## Archived receipts

All 20 project drivers passed offline with the [1cc0aca7 compiler](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873).
Each driver built its pinned translation in compiled and independent
assurance modes. The 69 entry pairs reproduced their expected ELF digests
and matched each other byte for byte. Together the programs occupy
727,984 bytes per mode.

The project links select the driver revisions. The source links select
the applications in their `translation.rev` files. Counts for proof
records and generated SDK tests are per assurance mode. Receipt files
are counted once per project. A file may cover several transactions or
one part of a signing session.

| Driver | Source | Entries | Proof records | SDK passed | SDK skipped | Receipt files |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| [bitcoin-spv](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/tree/a8788a385fe003ae8122f85f780b5023ec4eafe4/research/checked-v17) | [`a389f970`](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/tree/a389f970d56a076127aaf1ab061a7ea03dc6573d) | 3 | 75 | 30 | 6 | 1 |
| [cells-contracts](https://github.com/CellScript-Labs/cellscript-cells-contracts/tree/3ac83ccdc458b54f0d0a4d09647544acb02227bf/research/checked-v17) | [`74e07e06`](https://github.com/CellScript-Labs/cellscript-cells-contracts/tree/74e07e06def21652cf6b5f15e9d9cd1640cda2ab) | 4 | 398 | 26 | 22 | 1 |
| [cobuild](https://github.com/CellScript-Labs/cellscript-cobuild/tree/d7d08b01036313b36a8b3f0d734bd219c2d142d5/research/checked-v17) | [`5b0f200d`](https://github.com/CellScript-Labs/cellscript-cobuild/tree/5b0f200d6c816e83f8c612d138623e56ce4d3c0d) | 7 | 178 | 70 | 14 | 20 |
| [combine-lock](https://github.com/CellScript-Labs/cellscript-combine-lock/tree/c8e9b054b4af7bbf12d1b4adeeed8256a8054792/research/checked-v17) | [`285d5112`](https://github.com/CellScript-Labs/cellscript-combine-lock/tree/285d5112ae32198d803533a72af2aed60a9a7cf6) | 1 | 46 | 3 | 9 | 1 |
| [did-contracts](https://github.com/CellScript-Labs/cellscript-did-contracts/tree/d42bca4bd45c200f6e805d184d18d62b9d5d478d/research/checked-v17) | [`ef18c7c1`](https://github.com/CellScript-Labs/cellscript-did-contracts/tree/ef18c7c10f04d24971a30049100329cfede780b8) | 2 | 115 | 20 | 4 | 1 |
| [fiber](https://github.com/CellScript-Labs/cellscript-fiber/tree/4469981e87390ee226ebb0d4de2a8613015b6de7/research/checked-v17) | [`95f62919`](https://github.com/CellScript-Labs/cellscript-fiber/tree/95f629195304db0caff17f3e6408495e23f009e1) | 5 | 351 | 36 | 24 | 1 |
| [force-bridge-eth](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/f8d04acc8807e679bfeeb93cb4f02494d58bfa68/research/checked-v17) | [`718b2405`](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/718b24059e8a8d6b15838e8245d575f2b9fab4f9) | 6 | 200 | 53 | 19 | 1 |
| [ickb](https://github.com/CellScript-Labs/cellscript-ickb/tree/6ab07d0b8710f6a3076d921003e81e2ca05f7ce8/research/checked-v17) | [`e992113b`](https://github.com/CellScript-Labs/cellscript-ickb/tree/e992113b6d6c00d066a458a60093f9b1205da9ad) | 3 | 182 | 23 | 13 | 1 |
| [mldsa-falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/808fe41ef14135f28c478e14d06547a8452a6ac3/research/checked-v17) | [`4a75a9d1`](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/4a75a9d143ae10a8df18dab0f8c02bb2dfa5f22e) | 9 | 251 | 34 | 74 | 3 |
| [nervina-dex](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/1eec05045a148201d75e2a4bce9a849f61976603/research/checked-v17) | [`30eba534`](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/30eba53485693df53a2ea2576c902558b9edf2b2) | 3 | 88 | 16 | 20 | 3 |
| [nft-scripts](https://github.com/CellScript-Labs/cellscript-nft-scripts/tree/eff22581ee6bbcda2a6720e85c7981cf1ea5f8c4/research/checked-v17) | [`f0696b69`](https://github.com/CellScript-Labs/cellscript-nft-scripts/tree/f0696b69788be6017bc127ef956ac816e58e995d) | 3 | 247 | 30 | 6 | 1 |
| [nostr-binding](https://github.com/CellScript-Labs/cellscript-nostr-binding/tree/f07854cedc970a39fa631a928915daf72d859f37/research/checked-v17) | [`24def77e`](https://github.com/CellScript-Labs/cellscript-nostr-binding/tree/24def77ec9c6d5b407d5b5d1ef9b6b794b0438fa) | 2 | 36 | 13 | 11 | 1 |
| [perun](https://github.com/CellScript-Labs/cellscript-perun/tree/a51baf2d0ae8b660a3f3ff65b02cfd7697550b1a/research/checked-v17) | [`d3a7f4ee`](https://github.com/CellScript-Labs/cellscript-perun/tree/d3a7f4ee532d2a0c0a6b19f769b5cc75532b82dc) | 2 | 32 | 6 | 18 | 1 |
| [proxy-locks](https://github.com/CellScript-Labs/cellscript-proxy-locks/tree/4e5f0f1e0245de192cdd060ee7cea15b6bf3cd48/research/checked-v17) | [`378f76ca`](https://github.com/CellScript-Labs/cellscript-proxy-locks/tree/378f76ca4dce4bc298a589b45a79a63360f10a7e) | 8 | 93 | 31 | 65 | 1 |
| [quantum-resistant-lock](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/04f524681dc0e973571feb6bcc7c5ff742083aa0/research/checked-v17) | [`6f62247a`](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/6f62247aa734f5bb07b0a7ba8618973921e332d1) | 2 | 41 | 13 | 11 | 1 |
| [rgbpp](https://github.com/CellScript-Labs/cellscript-rgbpp/tree/13499200f6e0e6f9b828d6b49decbe65c25a1147/research/checked-v17) | [`c75455b6`](https://github.com/CellScript-Labs/cellscript-rgbpp/tree/c75455b6c05e928df7e6ea7462fe5833da6a088b) | 2 | 57 | 13 | 11 | 1 |
| [session-kit](https://github.com/CellScript-Labs/cellscript-session-kit/tree/1649c49656134f1368a9a23fb8143ebdb151a049/research/checked-v17) | [`2845d85f`](https://github.com/CellScript-Labs/cellscript-session-kit/tree/2845d85f11f3019872296469f904080df81163b4) | 1 | 87 | 3 | 9 | 1 |
| [spore](https://github.com/CellScript-Labs/cellscript-spore/tree/e1a5c7dd8b09ee7ea371ef648c5ce68c25e2ced0/research/checked-v17) | [`ad560a5e`](https://github.com/CellScript-Labs/cellscript-spore/tree/ad560a5eeb8663a24db280c5b1094aaebbf65aac) | 3 | 252 | 30 | 6 | 2 |
| [time-scripts](https://github.com/CellScript-Labs/cellscript-time-scripts/tree/ffcc0d2c5e0fd50a3c59b977274da1a9b7fc7484/research/checked-v17) | [`6078bcb4`](https://github.com/CellScript-Labs/cellscript-time-scripts/tree/6078bcb43a7b4e7da35f2e10cb1733270b3890a5) | 2 | 41 | 20 | 4 | 1 |
| [unique-cell](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/eab0475d7afd343375a44e5569fbef3ba5ac08db/research/checked-v17) | [`fc054c19`](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/fc054c19fcc06bb7a20bb93357d32a4cd2eae070) | 1 | 19 | 10 | 2 | 1 |
| Total | | 69 | 2789 | 480 | 348 | 44 |

## Scope and reproduction

Use the project prerequisites at each driver link. Keep its reference
programs, host revision and node binary pinned. Set `CELLC` to the
absolute path of the candidate compiler and put Node 22 and TypeScript
5.9.3 on PATH. Run `research/checked-v17/replay.sh` from each project
root with the arguments listed there. Omit `--fresh` for saved receipts.
The Co-Build driver also needs the compiler and CKB SDK Git checkouts.

The drivers verified all 44 receipt files by SHA-256. Nineteen projects
ran 26 Rust receipt tests. Co-Build matched 196 call records, ten Type
images and 44 refusals. The recorded hosts and reference binaries retain
their own identities. This replay cannot observe current node admission
or establish new cost measurements for every protocol.

Separate runs cover [fresh CPC deployments](SIGNING_TRANSCRIPT.md#authoring-v17-acceptance),
[Session Kit VM costs](CONTEXT_READS.md#authoring-v17-acceptance)
and the [Force Bridge trial](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/8d2960c047592b93983204e06839cf013e5fa56e/research/checked-bytes-v17).
The revised Force Bridge overlay passed all 101 fixed cost comparisons.
The default application measured here still uses its original source.

## Compiler rebuild and targeted replays

The [b6cbf49a compiler](https://github.com/CellScript-Labs/CellScript/commit/b6cbf49a0b373e8ba456c7d795afbe568fd09426)
rebuilt the 69 entries above with both assurance modes. Each driver used
its archived application and `research/checked-v17/check.mjs`. Every ELF
matched its pinned digest. All 138 ELFs and 69 independent lowering records
matched [8ce2dff0](https://github.com/CellScript-Labs/CellScript/commit/8ce2dff0e2da4d9f5efaff40c365bbdfd9a1e5f6)
byte for byte. Each mode recorded 2,789 proof records and 480 passing SDK
checks with 348 skipped. The rebuild checks compiler output. The following
runs exercised transactions separately.

* The [Nervina comparison](FIXED_SUM_RESULTS.md#inlined-nervina-lock)
  measured a native Lock using a boolean, a flat record and a payload enum.
* The [Force Bridge overlay](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/565bc685a34027bdb69127c5aacd279d39fdaa22/research/checked-bytes-v17)
  derived the Hash width from the encoding. Data2 and fixed identities
  each gave 37 accepts and 63 refusals. The missing dependency failed
  with code 5 before SPAWN. The 101 fixed comparisons preserved the
  original cost limits, including the zero-argument child observations.
* The [CPC verifier replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/a65797a4b3604c6b00b15c04c8ba741000545aad/research/verifier-cost-v17)
  recorded two fresh local deployments. Ten confirmed transactions ran
  22 child verifications. External execution accounted for 79,261,570
  of 83,115,763 Type cycles. The remaining cycles include policy logic,
  transaction reads, scheduling and loading. The saved replay checks
  the VM observations and uses the existing node receipts.

## Fresh signed transactions

The same compiler and application revisions passed the fresh node runs
for all 20 projects. The 21 disposable chains recorded 240 distinct
committed transaction hashes and 461 checked rejection observations.
These counts include setup, deployment, reference programs and mixed
transactions. A rejected candidate can have several observations.
The 69 entries count compiled pairs. Individual drivers exercise a
subset of those entries on a node.

| Project | Committed hashes | Rejection observations |
| --- | ---: | ---: |
| bitcoin-spv | 16 | 52 |
| cells-contracts | 16 | 12 |
| cobuild | 12 | 44 |
| combine-lock | 4 | 12 |
| did-contracts | 6 | 14 |
| fiber | 12 | 16 |
| force-bridge-eth | 22 | 18 |
| ickb | 8 | 16 |
| mldsa-falcon | 15 | 42 |
| nervina-dex | 28 | 30 |
| nft-scripts | 12 | 14 |
| nostr-binding | 13 | 20 |
| perun | 7 | 12 |
| proxy-locks | 7 | 15 |
| quantum-resistant-lock | 5 | 14 |
| rgbpp | 18 | 46 |
| session-kit | 13 | 19 |
| spore | 13 | 31 |
| time-scripts | 9 | 24 |
| unique-cell | 4 | 10 |
| Total | 240 | 461 |

Each committed step matched its archived file and record path. Each
had a positive cycle estimate. None of the 240 fresh hashes appeared
in the archived set. Use a fixed transaction corpus for cost comparisons.
The rejection labels, locations and exits agreed wherever recorded.
Six [Cells Contracts controls](https://github.com/CellScript-Labs/cellscript-cells-contracts/blob/e11be4a69903cfdb9eca25649565777d9268781a/node/src/receipts.rs#L200-L215)
bound a different program hash. The [account Type](https://github.com/CellScript-Labs/cellscript-cells-contracts/blob/e11be4a69903cfdb9eca25649565777d9268781a/node/src/main.rs#L251-L258)
binds the deployment's oracle. For both the translated and original
program, each control matched the Type of the corresponding seed output.

For the fresh runs use the pinned drivers in the first table with one driver change. The
[Co-Build replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/5d918b433816175ae47929985ff7498e3d9342e2/research/checked-v17)
uses the finalized transaction and verifier process checks at the
candidate compiler revision. It keeps the earlier 20 files as comparison
controls and checks the 28 verifier receipt files separately. For the
other 19 projects set `research/checked-v17/compiler.rev` to
`1cc0aca72963cfc32ae3f50d6d7341f0986e9873` in a disposable copy.
Leave the application, host and reference pins unchanged. Follow the
driver prerequisites above, set `CKB_BIN` to the integration binary
at `f7fa4436737756f97a24e254f22c13a36316ecea` and append `--fresh`.
The local node binary SHA-256 was
`4920513cd602d55393c860a20502a1b20b472a8d5b81d06f63579933585c21bb`.
