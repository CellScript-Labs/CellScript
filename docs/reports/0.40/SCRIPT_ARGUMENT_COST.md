# Script argument checks on 0.40

[Compiler 522454a41](https://github.com/CellScript-Labs/CellScript/commit/522454a41a74d99dc9dc14c495c4794647ce0028)
folds literal comparisons at the start of an inlined short-circuit
condition when the comparison must continue to a private decision with
the same exit. Reads and failures before that decision stay in place.
An absent Type Script still needs a presence test unless the caller
already proved presence at the same coordinate. See the
[argument readers](../../CELLSCRIPT_BYTE_ACCESS.md#checking-script-arguments).

## Matched rewrites

Each row compares two sources compiled with this single compiler.
Counts cover successful and rejected groups. Stack and touched guest
memory are maxima across the measured cases. Each source produced
identical executable bytes in Developer and Architect mode.

| Case | Groups | Group cycles, sum | Instructions, sum | ELF bytes | Observed stack bytes | Touched guest bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Unique Cell, manual | 54 | 1,247,202 | 308,848 | 12,968 | 2,448 | 24,576 |
| Unique Cell, checked | 54 | 1,246,680 | 308,695 | 12,952 | 2,432 | 24,576 |
| Perun Funds Lock, manual | 9 | 50,572 | 8,772 | 2,632 | 544 | 12,288 |
| Perun Funds Lock, checked | 9 | 50,572 | 8,772 | 2,632 | 544 | 12,288 |

The [Unique Cell experiment](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/08c9a453f0d53b06e2922584c7b62ff57470aa96/research/argument-cost)
uses the Type presence established during the output search. Every
exit agrees with both the manual implementation and the original Data1
program. The changed ELF changes Data2 identity. Only one of the 54
Data2 pairs has identical transaction bytes. A second comparison used
isolated contexts with one synthetic Type identity. All 54 packed pairs
and resolved inputs matched there. Savings of 4 to 10 cycles per group
persisted. Live deployments require a fresh code Cell.

The [Perun experiment](https://github.com/CellScript-Labs/cellscript-perun/tree/8fb02bbd46c06f00ca7620f3a4d45f5d4d19a232/research/argument-cost)
assigns separate errors to empty and wrong-width arguments while reusing
one size read. Both sources produced the same ELF. Explicit input
OutPoints made the packed transactions reproducible. All nine exits
and all measured costs matched, including the missing-channel refusal.

Each project ran two fresh local CKB 0.207.0 deployments and replayed
both signed receipts. Each Unique Cell trial committed three creations
and reproduced ten refusals. Each Perun trial opened, funded and closed
two channels with the original Channel Type. Each leg reproduced six
refusals. Different wallets and OutPoints affect total transaction costs.
The table isolates the tested group in CKB-VM.

## Unchanged sources

For a separate regression check, compile the entries listed below
with [cb3943e87](https://github.com/CellScript-Labs/CellScript/commit/cb3943e8755a51e4385fe4c70c4c473cd2466045)
and 522454a41. Use each linked directory's `source` tree, entry path,
kind and name. Select the CKB profile and RISC-V ELF, once per assurance
mode. Verify the matching artifact and source files with
`--deny-fail-closed` and generate the TypeScript builder for each result.

The 69 entries matched across both revisions and assurance modes on ELF
SHA-256, EffectFacts, ProofPlan records and runtime access descriptions.
Each mode covered 2,425 proof records. Each of the 138 new SDK packages
ran its generated tests using Node 22 and TypeScript 5.9.3. There were
480 passes and 348 conditional skips per mode. The counts cover the
selected entries only. The pinned iCKB benchmark, full integration
gates and production equivalence require separate evidence.

| Entry manifest | Entries | Proof records per mode | SDK passes per mode | Skips per mode |
| --- | ---: | ---: | ---: | ---: |
| [bitcoin-spv](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/blob/213a5f788133258b73ce1e15c7be669191260dae/research/authoring-v16/entries.json) | 3 | 44 | 30 | 6 |
| [cells-contracts](https://github.com/CellScript-Labs/cellscript-cells-contracts/blob/8b7f6cd3739b9bbe348ae59338c86af4a59c3ff6/research/authoring-v16/entries.json) | 4 | 392 | 26 | 22 |
| [cobuild](https://github.com/CellScript-Labs/cellscript-cobuild/blob/5941214ad869d6e4dd9be0175f9590b4834340d4/research/authoring-v16/entries.json) | 7 | 177 | 70 | 14 |
| [combine-lock](https://github.com/CellScript-Labs/cellscript-combine-lock/blob/8f9afac7c13cf3a8d14f2075352329abd012695e/research/authoring-v16/entries.json) | 1 | 46 | 3 | 9 |
| [did-contracts](https://github.com/CellScript-Labs/cellscript-did-contracts/blob/81b115bcda507da9ba8111be8ecdd8159c528650/research/authoring-v16/entries.json) | 2 | 114 | 20 | 4 |
| [fiber](https://github.com/CellScript-Labs/cellscript-fiber/blob/73123c2e2067aaf7d9c86a20b47bb68da82c67d9/research/authoring-v16/entries.json) | 5 | 259 | 36 | 24 |
| [force-bridge-eth](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/blob/7a1d271f77882626b7a6b845ee737478604e04c2/research/authoring-v16/entries.json) | 6 | 194 | 53 | 19 |
| [ickb](https://github.com/CellScript-Labs/cellscript-ickb/blob/d8d42914f70cd434f65c15d57c8c67f2633227af/research/authoring-v16/entries.json) | 3 | 153 | 23 | 13 |
| [mldsa-falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/blob/a99f6b337056e783da016613b748b49f6710d097/research/authoring-v16/entries.json) | 9 | 187 | 34 | 74 |
| [nervina-dex](https://github.com/CellScript-Labs/cellscript-nervina-dex/blob/8ae681b2020bd88a81db93f938a6be355a328446/research/authoring-v16/entries.json) | 3 | 66 | 16 | 20 |
| [nft-scripts](https://github.com/CellScript-Labs/cellscript-nft-scripts/blob/41683330b535d29596b17bfe8e122ba910733e42/research/authoring-v16/entries.json) | 3 | 259 | 30 | 6 |
| [nostr-binding](https://github.com/CellScript-Labs/cellscript-nostr-binding/blob/d0ff5f6f846f76b173b114fab25069c1f18cc8d1/research/authoring-v16/entries.json) | 2 | 36 | 13 | 11 |
| [perun](https://github.com/CellScript-Labs/cellscript-perun/blob/8fb02bbd46c06f00ca7620f3a4d45f5d4d19a232/research/authoring-v16/entries.json) | 2 | 26 | 6 | 18 |
| [proxy-locks](https://github.com/CellScript-Labs/cellscript-proxy-locks/blob/68590b31a550effba5fc3ec33eea30c35a0f011e/research/authoring-v16/entries.json) | 8 | 93 | 31 | 65 |
| [quantum-resistant-lock](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/blob/cc76f1002a54dda51d2c4a54d69edac8c9bbb2dd/research/authoring-v16/entries.json) | 2 | 28 | 13 | 11 |
| [rgbpp](https://github.com/CellScript-Labs/cellscript-rgbpp/blob/bc7f0f2ba6e14bd0692ff447388af4286ac1644d/research/authoring-v16/entries.json) | 2 | 50 | 13 | 11 |
| [session-kit](https://github.com/CellScript-Labs/cellscript-session-kit/blob/85ce55a756278d3464e551f193c94264554c491c/research/authoring-v16/entries.json) | 1 | 57 | 3 | 9 |
| [spore](https://github.com/CellScript-Labs/cellscript-spore/blob/bce8c9f0cef2b464ddf0bf84df3955bf9c323cc4/research/authoring-v16/entries.json) | 3 | 180 | 30 | 6 |
| [time-scripts](https://github.com/CellScript-Labs/cellscript-time-scripts/blob/39168095fd4b5a352493a819e43b7875d91efd6a/research/authoring-v16/entries.json) | 2 | 45 | 20 | 4 |
| [unique-cell](https://github.com/CellScript-Labs/cellscript-unique-cell/blob/08c9a453f0d53b06e2922584c7b62ff57470aa96/research/authoring-v16/entries.json) | 1 | 19 | 10 | 2 |
