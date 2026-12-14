# Trusted External Verifiers

**Status on 0.40.** The bounded verifier adapters delegate to external
programs. The CPC and Force Bridge SDK comparisons passed. The separate
Force Bridge wire migration remains blocked on cost.

CellScript can delegate to an existing CKB verifier through `EXEC` or
`SPAWN`/`WAIT` without claiming that the compiler has proved the delegated
program. The supported boundary is deliberately narrower than a general
"trust this program" escape hatch:

1. the source uses a `trusted_*` intrinsic and pins a compile-time 32-byte
   Cell data hash;
2. `Cell.toml` contains one exact, versioned declaration for that source scope,
   operation, and hash;
3. generated code loads the selected CellDep's `DATA_HASH` and rejects a
   mismatch before delegation;
4. typed semantics and ProofPlan classify the result as `trusted-external`,
   not `checked-static` or `checked-runtime`; and
5. the independent artifact checker requires the source-load, hash-check, and
   delegation operations to be one ordered sequence bound to the same CellDep
   operand, then binds that sequence to the declaration and machine evidence.

Unlisted external calls remain fail-closed under `DenyFailClosed`. A declaration
cannot make a raw `exec_*` or `spawn_*` call trusted, and trusted and raw
delegation cannot be mixed in the same scope.

## Source surface

The bounded source intrinsics are:

```cellscript
ckb::trusted_exec_cell_dep_no_args(dep, code_hash);

ckb::trusted_exec_cell_dep_u8_args(
    dep,
    code_hash,
    argc,
    arg0,
    arg1,
    arg2,
    arg3
);

ckb::trusted_exec_cell_dep_hex4(
    dep,
    code_hash,
    bytes,
    len0,
    len1,
    len2,
    len3
);

ckb::trusted_spawn_wait_cell_dep_no_args(dep, code_hash);

ckb::trusted_spawn_wait_cell_dep_hex4(
    dep,
    code_hash,
    bytes,
    len0,
    len1,
    len2,
    len3
);

let result = ckb::trusted_spawn_read_cell_dep_u64(dep, code_hash);
let payload = ckb::trusted_spawn_read_cell_dep_bytes(dep, code_hash, 81);
```

`code_hash` must be a compile-time `Hash` literal. `dep` selects a transaction
CellDep. The generated verifier resolves that exact CellDep, loads its complete
data hash, compares all 32 bytes with `code_hash`, and only then invokes the
bounded argument adapter. The four lengths partition at most 256 bytes into
exactly four lowercase hexadecimal arguments. A zero-length segment produces
an empty argument. The byte adapter passes up to four single-byte arguments.

Use `trusted_exec_cell_dep_no_args` for a verifier that replaces the
current process and consumes its inputs from the transaction. Declare
`operation = "exec"` and `adapter = "u8-args-v1"`. The compiler selects
the zero-count case of that adapter. The executed program receives zero
arguments. Its exit determines the result of the script group. A successful
EXEC never resumes the caller. A failed identity check or EXEC retains its
own error. Use `trusted_spawn_wait_cell_dep_no_args` with the
`spawn-wait` operation and `no-args-v1` adapter when the caller must resume
after the child exits.

`trusted_spawn_read_cell_dep_u64` passes no arguments and gives the child a
single inherited file descriptor for writing. It reads exactly eight bytes
as a little-endian `u64`, requires the stream to end, closes its read end and
waits for a zero child exit status. A short stream, extra data, a syscall
failure or a nonzero exit aborts the parent. End of stream can arrive as a
successful read of zero bytes or `OTHER_END_CLOSED`, depending on when the
child closes the descriptor. The caller interprets the returned word and
enforces its own acceptance predicate.

`trusted_spawn_read_cell_dep_bytes` returns a fixed `[u8; N]`. The width
`N` is a literal or closed module constant and ranges from 1 through 128.
The parent accepts a sequence of successful reads that fills exactly that
array. Every read before the array is full must advance within the remaining
extent. The parent checks end of stream, closes its descriptor and waits for
a zero exit status before publishing the array. A child can use
`pipe_write_bytes(fd, bytes)` on its inherited descriptor. The writer
returns zero after a complete write and a nonzero status on failure.
`pipe_write_packed(fd, value)` writes an owned fixed serializable value of
1–128 bytes through the same adapter, using its canonical packed layout.
Both forms retain the open descriptor requirement. The caller defines the
payload layout and validates its business values.

[CKB VM Syscalls 3](https://github.com/nervosnetwork/rfcs/blob/master/rfcs/0050-vm-syscalls-3/0050-vm-syscalls-3.md)

Successful `EXEC` replaces the current VM process and therefore does not return.
Statements written after a successful EXEC call are unreachable and must never
be cited as acceptance evidence; only the external verifier decides that success
path. They can still run after a failed syscall, where the generated adapter
fails closed before returning control to ordinary source code.
The `SPAWN` form waits for the child and accepts only a zero child exit status.
Argument construction, child memory, syscall errors, and non-zero child status
all fail closed through the ordinary runtime-error contract.

Use `no-args-v1` only for a verifier that consumes the inherited transaction
without argv. The caller checks the exact CellDep data hash before spawning.
The adapter sets argc, argv and the inherited descriptor pointer to zero.
It waits for that child and requires a zero exit status. A mapped guard can
translate a nonzero child exit after a successful WAIT. Hash, SPAWN and WAIT
failures remain terminal. The caller receives no typed payload. The
independent checker verifies the call shape, adapter body, private frame,
status path and failure branches. External business behavior remains trusted.

## Reviewing status calls in the SDK

Rust exposes [`verifier_status::review_status_verifier`](../src/verifier_status.rs).
Generated TypeScript packages expose [`reviewStatusVerifier`](../src/cli/verifier_status.ts)
and the immutable `statusVerifierBindings` catalog. Both select a binding
by its unique declaration name, recompute the data hash of the supplied
program and encode one input byte slice per argument. The result includes
the binding, the expected argument bytes without C terminators and the
outcome corresponding to the supplied process event.

```typescript
const review = sdk.reviewStatusVerifier("eth-proof", loadedProgram, [], {
  kind: "waited",
  child_exit: observedChildExit,
});
```

For `no-args-v1` the argument list must be empty. With `u8-args-v1`, one
zero byte encodes an empty string and still counts as one argument.
For `hex4-v1` supply all four binary parts in their original order.
Pipe results and typed proof policies need their own review and are
excluded from this catalog.

| Operation | Observed event | Adapter outcome |
| --- | --- | --- |
| EXEC | `replaced` | The caller does not resume. |
| EXEC | `exec-failed` | Transport failure with parent exit 1. |
| SPAWN/WAIT | `spawn-failed` or `wait-failed` | Transport failure with parent exit 1. No child status is available. |
| SPAWN/WAIT | `waited` with signed exit zero | The parent resumes and may still reject. |
| SPAWN/WAIT | `waited` with nonzero signed exit | Preserve the child status. Report the declared rejection and its parent exit, or exit 1 without a mapping. |

The host supplies the resolved bytes, argument inputs and event. A
review cannot establish the transaction's dependency index, the actual
dispatch, a successful WAIT or the verifier's business behavior. Compare
with the selected transaction and process trace for those observations.
The [paired SDK cases](../tests/support/verifier_status.rs) use synthetic
events to isolate the transport contract.

The [Force Bridge comparison](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/c5749299027740f39345ac10af18dd1f324dbb57/research/checked-bytes-v17)
pins [compiler 1cc0aca7](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873) and
checks that the upstream witness reader gets zero arguments and keeps
the instrumented run separate from the cost measurement. It compares
the four bounded witness selections with the transaction from that
measurement, including an absent field and a present empty field. The
[CPC comparison](https://github.com/CellScript-Labs/cellscript-cobuild/tree/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17)
pins [compiler 1cc0aca7](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873) and
reconstructs the four arguments from policy members and packed candidates.
For delayed approvals it retains all received proofs in the selector's
input and compares child observations through the first missing member.
Both comparisons matched process and WAIT observations. In each Force
Bridge series nine paths reached the verifier and six of those succeeded.
The missing dependency failed before SPAWN. CPC checked 196 preflight and
signed executions and rejected 44 altered exit observations.

## Manifest declaration

Each trusted call needs one matching declaration:

```toml
[[deploy.ckb.trusted_external_verifiers]]
schema = "cellscript-trusted-external-verifier-v1"
name = "audited-agent-v1"
scope = "action:verify"
operation = "exec"
adapter = "hex4-v1"
code_hash = "cf79590446a6a526fe7ee2e64a0c5f216ae6755f79fb966fd03cd0e718157f69"
hash_type = "data"
source_identity = "upstream project, release/commit, and deployed identity"
applicability = "the exact message and argument contract used by action:verify"
trust_basis = "reproducible bytes plus an identified audit or deployment record"
guarantees = [
  "accepts exactly the delegated protocol message",
  "returns non-zero for malformed authorization",
]
```

Valid scopes are the emitted semantic entry identities: `action:<name>`,
`lock:<name>`, and `helper:<name>`. `operation` is `exec` or `spawn-wait`.
EXEC accepts `u8-args-v1` or `hex4-v1`. SPAWN/WAIT accepts `no-args-v1`, `hex4-v1`,
`u64-output-v1` or `bytes-output-v1:N`. Write the byte width in decimal
without leading zeroes, for example `adapter = "bytes-output-v1:81"`.
The declared width must equal the exact width at the source call.
Version 1 accepts only `hash_type = "data"`: the runtime contract is the exact
CKB `DATA_HASH` of the selected CellDep, not a Type ID, Script hash, source-file
hash, package name, or deployment label. Hash text is exactly 64 lowercase hex
digits without a `0x` prefix.

All descriptive fields and between one and 64 guarantees are mandatory; each
text field is bounded to 4,096 UTF-8 bytes. A package may declare at most 1,024
trusted verifier bindings and retain at most 1,024 matching call sites. They are
recorded audit claims. The compiler validates their presence and exact binding,
but it does not independently establish the truth of prose such as “audited” or
“deployed for N blocks.” Authors and reviewers remain responsible for that
evidence.

Declarations are exact and closed:

- a source call without a matching declaration is `E2113`;
- an unused declaration is `E2113`;
- duplicate `(scope, operation, adapter, code_hash)` bindings or duplicate names are
  `E2113`;
- unknown declaration fields, non-canonical hashes, unsupported operations,
  or empty evidence fields are rejected; and
- raw external delegation remains `E2105` under `DenyFailClosed`.

## Evidence and checker boundary

The trusted-external record was introduced in metadata schema 66 and remains
unchanged in current schema 82. `cellscript-typed-semantics-v19` carries the canonical
trusted-verifier record in runtime metadata, CKB constraints, typed semantics,
and the verified lowering bundle. The copies must agree exactly. Its fixed
fields include:

```text
identity_binding = runtime-load-cell-data-hash-before-delegation-v1
evidence_tier = trusted-external
compiler_proves_internal_semantics = false
```

The independent checker rejects an artifact if the record is removed, its hash
or evidence tier changes, the matching ProofPlan is absent, the target hash is
not a typed constant, or the load/hash/delegate sequence no longer uses the
same CellDep operand. Existing typed-to-machine checks then bind that typed
sequence to the ELF.

For `u64-output-v1` the checker binds the typed hash to the actual read-only
ELF bytes loaded at the call site. It checks the call inventory and the
runtime instructions for the hash comparison, descriptor transfer, exact
read, stream closure, wait and abort paths.

For `bytes-output-v1:N`, the checker also binds the width in the typed call
and deployment declaration to the machine argument. It checks the read
loop and verifies publication of the caller-owned result to the typed local.
The writer has an independent check of its runtime body, argument width
and readable buffer extent. The checker derives the packed width from the
typed value and its layout.
[CKB-VM and artifact verification tests](../tests/trusted_external.rs)

`trusted-external` means only:

- the selected external bytes have the declared CKB data hash;
- the supported EXEC or SPAWN/WAIT adapter is actually invoked; and
- for SPAWN/WAIT, the child must report success.

It does **not** mean that CellScript proved the external program's authorization
logic, parser, cryptography, state transition, audit history, deployment
longevity, or suitability for any use outside the declaration's applicability.

## Relationship to the adopted authoring target and issues

This is the bounded implementation of the direction reserved by authoring
contracts A2 and A4: an external mechanism may supply a guarantee only when its
exact identity, applicability, and required guarantee are explicit and actually
enforced. It also addresses the authenticated-external portion of the #10/#11
issue reconciliation without treating an ordinary source type, audit label, or
owner value as foreign authority.

The trusted-external implementation intentionally does not close the broader
Script identity API item. Version 1 binds CellDep `DATA_HASH`; it does not parse
an address, construct a Lock Script, validate a Type ID, or authenticate a
caller.

## Deployment and review checklist

Before treating a trusted declaration as release evidence:

1. reproduce or independently obtain the exact delegated bytes;
2. compute their CKB data hash and compare it with both source and manifest;
3. identify the upstream version, deployment, audit, and argument ABI;
4. test positive and adversarial transactions against the actual bytes in
   CKB-VM;
5. retain a substitution negative proving that a different CellDep fails before
   delegation; and
6. run the independent artifact checker and the matching release gate.

This mechanism makes an external verifier dependency explicit and enforceable.
It does not convert third-party code into compiler-proved CellScript semantics.
