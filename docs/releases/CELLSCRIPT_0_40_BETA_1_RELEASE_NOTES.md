# CellScript 0.40.0-beta.1

Use this GitHub prerelease with test assets. Upgrade the compiler, independent
checker and editor together. The [acceptance record](../CELLSCRIPT_0_40_CAPABILITY_LEDGER.md)
still has open items.

## What changed since Alpha 1

A transaction builder chooses which program sits at each dependency index.
If a Lock expects a BIP340 verifier at index 3, knowing the index alone
cannot tell the Lock which program will run. Beta 1 requires the contract
author to supply the expected data hash of the verifier executable.

```cellscript
verifier::btc::bip340::require_signature_from_cell_dep(
    3, VERIFIER_DATA_HASH, message, pubkey, signature
);
```

Use a 32-byte hash literal or a module constant derived from the reviewed
verifier bytes. For dependency 0, the shorter form is
`verifier::btc::bip340::require_signature(VERIFIER_DATA_HASH, message, pubkey, signature)`.
The compiled code checks the hash before it spawns the verifier. A mismatch
stops execution. The independent checker verifies that the check and call
refer to the same dependency and hash.

Existing deployments retain their original code. Review the verifier, the
signed message and the authorized key separately. This beta rejects hashes
from witnesses and Script arguments. [Issue #194](https://github.com/CellScript-Labs/CellScript/issues/194)
discusses how a spending Lock could commit to a verifier in its arguments.

Other changes affect how contracts and tools handle data.

- Conversions must use the input on every successful path. Order and
  MetaPoint pairing checks reject repeated claims across sparse inputs.
- The backend preserves signed loads and wide values across calls. The
  independent checker checks executable boundaries and control flow.
- Package hashes now include field lengths. Diagnostic compilations bypass
  persistent caches. Builders for bounded outputs require the deployed
  Script and resolved input types.

## Upgrade and verify

1. Install the matching tools from the [release](https://github.com/CellScript-Labs/CellScript/releases/tag/v0.40.0-beta.1).
   Verify the downloaded files against `SHA256SUMS`. Run
   `cellc language-contract --json` and check for `0.40.0-beta.1`, Edition
   `2027` and source semantics ending in `authoring-v18`.
2. Set `cellscript_version = "=0.40.0-beta.1"` in each package. Update
   verifier calls, run `cellc lock` and review each changed `Cell.lock`.
3. Rebuild the ELF, metadata, lowering record, source map and generated
   clients together. Verify them before using them in a test transaction.

From the tagged source, try the token example with both tools on your path.

```sh
cd examples/token
cellc check --frozen --target-profile ckb
cellc build --frozen --target riscv64-elf --target-profile ckb --entry-action transfer_token --artifact-assurance independent
cellc verify-artifact build/main.elf --verify-sources --json
cellscript-artifact-checker --artifact build/main.elf --metadata build/main.elf.meta.json \
  --lowering-record build/main.elf.lowering.json --source-map build/main.elf.sourcemap.json
```

## Validation and outstanding checks

The maintainer authorized this GitHub prerelease after local validation.
The release includes a validation archive and a publication receipt.
The following checks reproduce the distinction between package consistency
and release acceptance.

```sh
./scripts/cellscript_gate.sh commit
cargo run --quiet --locked -p cellscript-tools --bin cellscript-tools -- --root . check-business-corpus
CELLSCRIPT_RELEASE_VERSION=0.40.0-beta.1 CELLSCRIPT_RELEASE_REQUIRE_TAG=1 ./scripts/cellscript_gate.sh release
```

**The formal release gate fails at the capability ledger.** The ledger
remains at `candidate`. The 18 entries awaiting acceptance are #109, #121,
#123, #128, #133, #139, #143, #144, #145, #147, #148, #149, #150, #151,
#152, #153, #154 and #155. The `repository_gates`, `selected_network_evidence`
and `release` decisions remain pending.

Two other records also remain at `candidate`. These are recorded
prerequisites that the gate does not reach on this run.

| Record | Pending requirements |
| --- | --- |
| [Business corpus](../../tests/fixtures/business_corpus.json) | `backend`, `ci`, `deployment`, `dev`, `node_admission`, `release` |
| [Cryptographic capabilities](../../tests/fixtures/cryptographic_capability_matrix.json) | `release_gate`, `selected_network_deployment` |

The ledger check stops the release gate before its CI stage, auxiliary checks and
production CKB stateful scenarios. The local tests establish no selected
network deployment or production acceptance. See the
[gate policy](../CELLSCRIPT_GATE_POLICY.md) for the full criteria.
