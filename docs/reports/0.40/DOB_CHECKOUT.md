# Reproducing the DOB profile checkout

On 14 December 2026 a fresh clone of [79fe860d](https://github.com/CellScript-Labs/CellScript/commit/79fe860d2e20c35b7e73a71800fe5347e59f8f39)
received `upload-pack: not our ref` for
`d4fbb963e64d5810bf132a2bed6cb56cbf8217bf` from the configured upstream.
The missing tree cannot be compared. The [replacement](https://github.com/CellScript-Labs/dob-evo/tree/e4654d579308eabbe082e9df2b4e6c75793c0035)
derives from the preceding retrievable gitlink
[`a60bceba`](https://github.com/CellScript-Labs/dob-evo/tree/a60bceba3cf08633022d38d849340b7220ac8ea9).
The three schema files, eleven fixture descriptions and two proof documents
retain the same Git trees. The profile retains its three action names,
field order, event hash domains, guard order and state identity. The event
uses a create-only resource.

## Fresh checkout

Use a new directory and no reference repository. The submodule command
uses the gitlink recorded by the parent. A branch tip can move.

```sh
git clone --no-local --branch 0.40 --single-branch https://github.com/CellScript-Labs/CellScript.git
cd CellScript
dob=proposals/evolving-dob/evolving-dob-profile-v1
git submodule update --init -- "$dob"
git -C "$dob" rev-parse HEAD
git -C "$dob" diff --exit-code a60bceba3cf08633022d38d849340b7220ac8ea9 HEAD -- schemas fixtures proofs
```

The expected DOB revision is `e4654d579308eabbe082e9df2b4e6c75793c0035`.
For the original failure, check out the parent at `79fe860d` before the
submodule command in a separate fresh clone.

On 15 December 2026 a fresh shallow clone of
[7812136c](https://github.com/CellScript-Labs/CellScript/commit/7812136cf2273b874996b27d1c7c262fe1f76c24)
over SSH initialized all four submodules recursively without a local
reference repository. All gitlinks matched, the working tree stayed
clean and the DOB schema, fixture and proof comparison above passed.

## Profile evidence

[Compiler a42bb6bd](https://github.com/CellScript-Labs/CellScript/commit/a42bb6bdef103400144b76f69f51b2a77e034887)
built the package under the production policy. The offline package
check and a disposable deployment used Edition 2027 authoring v17,
metadata 82 and [CKB 0.207.0](https://github.com/nervosnetwork/ckb/commit/f7fa4436737756f97a24e254f22c13a36316ecea).
The deployment tool resolved the integration chain's funding Lock from
the genesis data hash. Its old fixed index selected a different Cell.

The node committed the 40,696-byte code Cell. Its live data hash was
`0x8b317287d28a258d138c26cd90eb6c3fdb5a9286aa04804438c89b78ed50b822`.
The tool checked the locked artifact, offline and live Registry identity,
three action plans and the generated TypeScript builder. The independent
profile [documents the commands](https://github.com/CellScript-Labs/dob-evo/blob/e4654d579308eabbe082e9df2b4e6c75793c0035/README.md#quick-start).
The fixtures describe action scenarios. Deployment alone gives no
execution result for those scenarios and no production equivalence claim.
