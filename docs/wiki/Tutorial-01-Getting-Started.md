# Tutorial 01: Getting Started

This chapter gets you from a fresh checkout to one compiled CellScript artifact.
Do not worry about learning the whole language yet. The goal is smaller: build
the compiler, compile one example, and see how the executable artifact and its
metadata sidecar belong together.

By the end, you should be able to answer three questions:

- did the compiler run;
- where did the artifact go;
- how do I check that the artifact matches the metadata I expected?

## Prerequisites

You need a Rust toolchain with Cargo support for the repository MSRV. You do not
need an external RISC-V toolchain for the built-in assembler path used here.

Start by cloning the repository and running the test suite:

```bash
git clone https://github.com/CellScript-Labs/CellScript.git
cd CellScript
cargo test --locked
```

The compiler does not require every optional submodule. If you plan to build or
package the local VS Code extension, initialize its pinned commit explicitly:

```bash
git submodule update --init editors/vscode-cellscript
```

An empty `editors/vscode-cellscript` directory means the submodule has not been
initialized; it does not mean the extension sources were removed.

If this fails, fix the local Rust or repository setup before continuing. It is
much easier to understand compiler errors after the checkout itself is known to
be healthy.

## Build the Compiler

Build the `cellc` binary:

```bash
cargo build --locked --bin cellc
```

You can invoke it through Cargo:

```bash
cargo run --locked --bin cellc -- --help
```

Or call the built binary directly:

```bash
./target/debug/cellc --help
```

Both forms are useful. `cargo run` is convenient while developing the compiler.
The direct binary is closer to how users call `cellc` after installation.
The top-level help shows both direct source mode and the package command surface.
Package commands have their own help pages:

```bash
./target/debug/cellc build --help
./target/debug/cellc check --help
./target/debug/cellc init --help
```

To list every package command without the direct source options, use:

```bash
./target/debug/cellc --list
```

Runtime error explanations are available from the top level, matching the
compiler-style flow of reading an error and asking for the code behind it:

```bash
./target/debug/cellc --explain E0001
```

When `cellc check` finds several independent frontend errors, it prints each
one with its own `file:line:column` source snippet before the final summary.

## Compile One Source File

Start with `examples/token.cell`. It is small, but it already shows the main
language ideas: a resource, actions, explicit Cell movement, and CKB-compatible
output.

Compile it to RISC-V assembly:

```bash
cargo run --locked --bin cellc -- examples/token.cell --target riscv64-asm --target-profile ckb --primitive-strict 0.16 -o /tmp/token.s
```

Then compile the same source to ELF and request independent verification:

```bash
cargo run --locked --bin cellc -- examples/token.cell --target riscv64-elf --target-profile ckb --primitive-strict 0.16 --artifact-assurance independent -o /tmp/token.elf
```

After the ELF build, look for the complete verified-artifact bundle:

```text
/tmp/token.elf
/tmp/token.elf.meta.json
/tmp/token.elf.lowering.json
/tmp/token.elf.sourcemap.json
```

Treat all four files as one build result. The ELF is what runs. Metadata
explains source identity, target profile, schema, runtime requirements, and
verification obligations. The lowering record and source map expose the
bounded structural contract checked against final machine bytes.

## Verify the Artifact

Now ask a narrow but important question: does this four-file bundle satisfy the
standalone structural checker and the CKB profile you expected?

```bash
cargo run --locked --bin cellc -- verify-artifact /tmp/token.elf --expect-target-profile ckb
```

When you want the metadata source hashes checked against files on disk, add
source verification:

```bash
cargo run --locked --bin cellc -- verify-artifact /tmp/token.elf --verify-sources --expect-target-profile ckb
```

This is still compiler-side evidence. It is not a CKB transaction test. Later
chapters explain the difference, but this check is the right first habit.

## Use the CKB Profile Consistently

For CKB artifacts, keep the profile explicit:

```bash
cargo run --locked --bin cellc -- examples/token.cell --target riscv64-elf --target-profile ckb --primitive-strict 0.16 -o /tmp/token.ckb.elf
cargo run --locked --bin cellc -- verify-artifact /tmp/token.ckb.elf --expect-target-profile ckb
```

If a source depends on an unsupported CKB runtime shape, the CKB profile should
reject it instead of silently producing an artifact with unclear assumptions.
That fail-closed behavior is intentional.

## Next

Once you can compile and verify one file, continue with
[Language Basics](https://github.com/CellScript-Labs/CellScript/wiki/Tutorial-02-Language-Basics). The next chapter explains
what you are looking at inside a `.cell` file.
