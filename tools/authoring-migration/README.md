# Migrating a frozen authoring-v14 package graph

This offline tool reads an unchanged directory containing only the packages
being migrated. Include all local dependencies and their original version 5
locks. Use a sibling destination that does not exist. The output omits Git
state, build directories, dependencies under `.deps` and package caches.
Use a clean input without links or external dependencies. Run once for each
environment you need to verify, in separate output directories.

Build the old reader outside the current compiler. With a clean checkout of
`281689b635185c3b939cc960f8def00fcff739cb` at `$OLD`, run the following from
the v15 checkout using the pinned Rust toolchain.

```bash
export CARGO_TARGET_DIR="$(mktemp -d)"
(cd "$OLD" && cargo build --locked -p cellscript --lib --bin cellc)
export V14_CELLC="$CARGO_TARGET_DIR/debug/cellc"
export V14_READER="$CARGO_TARGET_DIR/read-v14"
rustc --edition=2024 tools/authoring-migration/v14.rs \
    --extern cellscript="$CARGO_TARGET_DIR/debug/libcellscript.rlib" \
    -L dependency="$CARGO_TARGET_DIR/debug/deps" -o "$V14_READER"
export CARGO_TARGET_DIR="$(mktemp -d)"
cargo build --locked -p cellscript --bin cellc
export V15_CELLC="$CARGO_TARGET_DIR/debug/cellc"
node tools/authoring-migration/migrate.mjs input converted dev library app
node tools/authoring-migration/migrate.mjs converted repeat dev library app
diff -rq converted repeat
```

Replace `dev` with `-` for the default environment. A single package at the
input root uses `.` as its only package argument. Every package must pass
frozen checking in both epochs. The old AST determines which implicit exports
need `pub`. A shared declaration gains explicit contention. Only an explicit
Cell claim result can produce a claim policy. Examine any failed claim site
before changing it. A scalar claim has no automatic conversion. Two named transcript columns
become a single pair of vectors. For computed argument expressions, review
the evaluation order and use inline offset and length pairs where appropriate.

The tool permits changes to source hashes in locks and rejects other graph
changes. Inspect `.authoring-v15.json` for before and after file digests and
the tab-separated declaration inventory. A second run checks that receipt and
the current frozen packages before copying unchanged files. Keep the receipt
with the review evidence. Separately verify the exported interface, policy
bindings, scheduler evidence, executable bytes and transaction behaviour
before adopting the converted sources.
