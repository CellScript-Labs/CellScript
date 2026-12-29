# CellScript 0.40.0

[GitHub downloads](https://github.com/CellScript-Labs/CellScript/releases/tag/v0.40.0) · [Source contract](../CELLSCRIPT_SOURCE_CONTRACT.md) · [Changelog](../../CHANGELOG.md)

**Use test assets.** The maintainer authorized this stable GitHub release
under a one-time exception. The formal release gate remains blocked.
Production use and deployment on a selected network have no approval.

## What changed

- **Compose transactions.** A [Recipe](../CELLSCRIPT_RECIPE_DESIGN.md)
  names results and checks that actions agree about shared outputs before
  signing. The [finance SDK](../../examples/ckb-sdk-builder/README.md)
  adds a Claim-funded exact-output route and avoids packing identical
  resolved transactions twice during recovery.
- **Review what runs.** BIP340 calls require the expected verifier data
  hash as a compile-time constant. The compiler checks the selected
  dependency before execution. The independent checker verifies the binding.
- **Track ownership.** Successful conversions must use their input. The
  compiler checks explicit retirement policies and rejects duplicate pairing
  claims. The backend preserves signed loads and wide values across calls.

## Upgrade

1. Verify downloaded assets against `SHA256SUMS`. The Linux x86-64 GNU
   archive contains `cellc` and `cellscript-artifact-checker`. Install the
   matching VSIX. Run `cellc language-contract --json` and check for
   `0.40.0`, Edition `2027` and `authoring-v18`.
2. Set `cellscript_version = "=0.40.0"` in each package. If upgrading
   from 0.33, replace implicit destruction with the [explicit policy](../CELLSCRIPT_LINEAR_OWNERSHIP.md)
   that matches the asset. For a verifier at index 3, use
   `verifier::btc::bip340::require_signature_from_cell_dep(3, VERIFIER_DATA_HASH, message, pubkey, signature)`.
   Derive the constant from the reviewed executable.
3. Run `cellc lock` and review the regenerated lockfiles. Rebuild the ELF,
   metadata, lowering record, source map and generated clients together.
   Existing on-chain code remains unchanged.

Run the following from the tagged checkout with both tools on your path.

```sh
cd examples/token
cellc check --frozen --target-profile ckb
cellc build --frozen --target riscv64-elf --target-profile ckb --entry-action transfer_token --artifact-assurance independent
cellc verify-artifact build/main.elf --verify-sources --json
cellscript-artifact-checker --artifact build/main.elf --metadata build/main.elf.meta.json \
  --lowering-record build/main.elf.lowering.json --source-map build/main.elf.sourcemap.json
```

## Validation and limits

The release includes a validation archive and a publication receipt. The
[Roadmap I results](../reports/0.40/DEFI_ROADMAP_ACCEPTANCE.md) cover
the earlier alpha source at `a98cbce7`. Those private-node measurements
and full integration gates were not repeated for this tag. The current
[inventory](../../tests/fixtures/finance_m0_evidence_inventory.json)
binds the updated model sources. It supplies no new node measurements.

| Record | Outstanding checks |
| --- | --- |
| [Capability ledger](../CELLSCRIPT_0_40_CAPABILITY_LEDGER.md) | 18 capability decisions, repository gates, selected-network evidence and release approval |
| [Business corpus](../../tests/fixtures/business_corpus.json) | Dev, CI, backend, node admission, deployment and release on this candidate |
| [Cryptographic capabilities](../../tests/fixtures/cryptographic_capability_matrix.json) | Release gate and selected-network deployment |

The [gate policy](../CELLSCRIPT_GATE_POLICY.md) still applies to later versions.
This publication makes no audit, consensus-equivalence or production claim.
