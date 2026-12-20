# CellScript 0.40.0-alpha.1

Start with a token transfer. Change the recipient, build the contract and
check where the tokens go. Then try a swap. When several actions share a
transaction, you can now follow the output of one action into the next and
check the complete transaction before a wallet signs it.

## What you can try

- **Put several actions in one transaction.** A [Recipe](../CELLSCRIPT_RECIPE_DESIGN.md)
  gives each result a name. If two actions use the same output, the builder
  checks that they agree on what that output contains.
- **See why a transfer failed.** Give a check a message in the contract.
  The first failed check identifies what went wrong. The simulator also keeps
  the declared width of small unsigned numbers through subtraction and shifts.
- **Follow a payment from start to finish.** The [market examples](https://cellscript.dev/defi/)
  show how a quote changes when someone else spends an input. The
  [Fiber walkthrough](https://cellscript.dev/fiber/) follows a payment through
  two channels. Both use test data.
- **Try the examples without installing Rust.** The [Playground](https://cellscript.dev/playground/?example=token)
  opens the token example with its source files. Use the native compiler for a
  RISC-V executable and independent verification.

## Upgrading from 0.33

1. Update the compiler, VS Code extension and browser compiler together.
   Run `cellc language-contract --json`. Look for `0.40.0-alpha.1`, edition
   `2027` and a source identifier ending in `authoring-v17`.
2. Set `cellscript_version = "=0.40.0-alpha.1"` in each package you want to
   try. Run `cellc lock` and review the changes to `Cell.lock`.
3. Spell out how a burn is checked. The [token example](../../examples/token/src/main.cell)
   declares both `consume` and `burn` and uses `destroy_singleton_type(token);`.
   Choose the policy that fits your asset. The old `has destroy` and
   `destroy value;` forms no longer compile. See the
   [migration guide](../../tools/authoring-migration/README.md).
4. Rebuild the executable, metadata, lowering record, source map and generated
   client together. Old files can describe different checks. This version
   uses metadata 82, typed semantics 19 and build plan 3.

## Check the token example locally

With the matching `cellc` on your path, run these commands from the source root.

```bash
cd examples/token
cellc check --frozen --target-profile ckb
cellc build --frozen --target riscv64-elf --target-profile ckb --entry-action transfer_token
cellc verify-artifact build/main.elf --verify-sources --json
```

## Scope

Use this preview with test assets. The [0.40 acceptance record](../CELLSCRIPT_0_40_CAPABILITY_LEDGER.md)
still has open checks, including validation on a selected network. The
[website guide](https://cellscript.dev/docs/whats-new/) and
[changelog](../../CHANGELOG.md) cover more examples and compiler changes.

## Checks for this preview

On December 20, 2026 the maintainer approved this preview after local
validation. The compiler passed 1,370 unit tests and 281 CLI tests. The
standalone checker passed 148 tests with one ignored. The 22 locked examples
passed 23 checks, including both environments of the dependency graph.
The browser compiler, VS Code package, bilingual site and commit checks passed.

**The full release gate stopped.** The 0.40 ledger still lists 18 capabilities
awaiting acceptance. Independent review, complete repository gates and
selected-network evidence remain open. Download the validation archive and
`publication-receipt.json` from the [release page](https://github.com/CellScript-Labs/CellScript/releases/tag/v0.40.0-alpha.1)
to see the test results and the gate output.
