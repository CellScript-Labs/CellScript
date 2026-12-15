# Packed transaction signing transcripts

The first native profile in [#145](https://github.com/CellScript-Labs/CellScript/issues/145)
is `cellscript-packed-transaction-blake2b-256-v1`. It computes a digest.
The application still has to check the signer, policy, replay context and
coverage of every business input. A digest comparison against a value supplied
by the same caller provides no authorization on its own.

The [acceptance record](reports/0.40/SIGNING_TRANSCRIPT.md) links the
twenty signing profiles, signed node evidence and measured costs.

## Byte contract

```cell
module native_message;
pub action verify(witness expected: Hash) -> u64 {
    let digest = ckb::transaction_blake2b_personalized([], b"a", b"bc", b"ckb-tcob-sighash");
    require digest == expected;
    return 0;
}
```

This test vector hashes `abc` under `ckb-tcob-sighash`. The expected digest is
`ab981f884d40f582e525d7ff161a581dadcfc766634c4ae410a63be993c99849`.

1. Initialize unkeyed sequential BLAKE2b with a 32-byte output and a
   personalization of 0 to 16 bytes, padded on the right with zeros.
   Personalization changes the parameter block. It contributes no message bytes.
2. Stream the prefix, then each half-open range in declaration order, then
   the suffix. The input is the complete serialized Molecule Transaction
   available to the executing script, including witnesses. There are no
   implicit lengths, separators, substitutions, input Cell resolutions or
   witness exclusions. Repeated and overlapping reads retain multiplicity.
3. Use at most 32 ranges. Each local byte string other than
   the domain is limited to 256 bytes. Counts must match. An empty range may
   begin at the end of the transaction. Invalid ranges, arithmetic overflow,
   unavailable data and oversize vectors fail closed.

## Authoring ranges

Write a bounded array of inline `(offset, length)` pairs. Each component
has type `u64`. The compiler evaluates the offset and length once in that
order before the next pair. The empty array selects no transaction bytes.

```cell
fn policy_digest(identity: Hash) -> Hash {
    return ckb::transaction_blake2b_personalized(
        [(12, ckb::transaction_u32_le(8) - 12)], identity.0, b"", b"cs-cpc-auth-v1",
    );
}
```

For a runtime count, pass the two already constructed vectors together as
`(offsets, lengths)`, both of type `Vec<u64>`. Their counts are checked
at runtime. Both source forms use the same ordered columns in the checked
transcript record. A call with separate offset and length arguments is
rejected. Prefix, suffix and domain accept fixed byte arrays or bounded
byte vectors. Use `bytes::concat` for static message components and
`extend_from_slice` for a fixed part of a dynamic message. Any required
framing is explicit. `ckb::transaction_blake2b_gather(ranges, prefix, suffix)`
uses the fixed `ckb-default-hash` parameter.

### Length prefixes on individual reads

The personalized call also accepts inline triples. For example, if the
packed bytes at offset 16 are `abc`, the following code hashes the local
prefix, `03 00 00 00 61 62 63`, eight zero bytes, `61` and the local suffix.

```cell
fn framed_digest() -> Hash {
    return ckb::transaction_blake2b_personalized(
        [(16, 3, "u32-le"), (19, 0, "u64-le"), (16, 1, "raw")],
        b"prefix", b"suffix", b"CellScript-v1",
    );
}
```

Use one literal per read. `"raw"` adds no bytes, `"u32-le"` adds four and
`"u64-le"` adds eight. Lengths count only the original payload bytes.
Tuple arities cannot be mixed. A list containing only raw reads uses
the same executable path as pairs. Runtime columns support raw reads only.

The framed operation has profile `cellscript-framed-transaction-blake2b-256-v1`.
Its sixth operand packs the frames into one u64, starting at the low
two bits. Values 1, 2 and 3 select raw, u32 and u64 respectively. The
runtime rejects a missing or extra frame and rejects lengths outside
the u32 coordinate space. It streams up to 66 descriptors, including
prefix and suffix. The 1,712-byte wrapper frame holds descriptors and
local state. It does not hold a copy of the message. This size excludes
the caller, hash engine and other active frames.

## Review and replay

Every operation in `runtime.signing_transcripts` has a mandatory `kind`.
The two variants of `Operation` are `packed` and `raw-without-cell-deps`.
Regenerate artifacts and builders together. Untagged records fail admission.
Both variants identify the owner, block, instruction, result and profile.
Only a packed operation can be selected with `Operation::packed()`.

For a packed operation the compiler records typed local IDs for offsets, lengths, prefix, suffix
and result at each entry, block and operation. A personalized operation
also names its domain local with `{"kind":"local","id":n}`. The fixed gather
binds `{"kind":"ckb-default-hash"}` and has four operands. The independent
checker reconstructs these calls, checks their respective runtime accesses
and verifies the streaming machine contract. ProofPlan records how the
domain is initialized.

Each packed site carries mandatory `frames` and `constraints` derived from the typed
operations. The frames list is empty on the plain profile. A framed
site records every tag in order, including raw reads. Rebuild the metadata
and generated SDK together. Sites missing either field fail validation.

| Constraint | Checked by the Rust and generated TypeScript evaluators |
| --- | --- |
| Literal bytes | Exact value and declared length, including trailing zeros in personalization. |
| Width | Exact byte count when fixed-width components have dynamic contents. |
| Ordered column | Exact number of coordinates, preserving their order, repeats and zero-length reads. |
| Packed u32 | Read four little-endian bytes at a literal offset, then apply checked subtraction and addition in that order. A short read, intermediate underflow or final overflow rejects. |
| Dynamic | The application resolves the value and authenticates its source. Profile limits and span checks still apply. |

For the `policy_digest` helper above, the SDK checks a single span
starting at byte 12 and ending at the u32 stored at byte 8, a 32-byte
prefix, the exact empty suffix and the literal personalization. The
application must still compare the 32 bytes with the deployed Type Script
hash. Cross-block vectors, inputs from unrecognized helpers and values
that escape the tracked construction can remain dynamic. Inspect the
constraints before accepting a site for an application that needs these
checks. The independent checker rejects alterations to this record even
if the supplied message still hashes to the same digest.

With constant folding and dead-code elimination enabled, a private
16-byte literal equal to `ckb-default-hash` immediately preceding the
personalized call can use the fixed gather. This removes the temporary
vector and its writes. Shared vectors, short or different domains,
intervening operations and bodies with tracked borrows keep the original
path. No span reads are merged or reordered.

For a plain site, use `Site::digest(&input, packed)` or the generated
`packedTranscriptDigest`. These APIs reject framed sites. For either
hash profile, use `Site::signing_digest(&transcript, packed)` in Rust or
`reviewSigningSite(index, packed, transcript)` in TypeScript. Both check
the profile, domain, ordered frames and argument constraints. Compare
the descriptor and the tagged digest with the authorized request.
For a prepared session call `Request::check_packed_site` before wallet
dispatch and again during revalidation. A direct message cannot match
a hash site. `reviewSigningMessage` replays a host message independently
and makes no claim about the selected executable. It is also available
for ordinary wallets and externally verified messages. When the guest
has neither operation, the builder omits `signingTranscripts`,
`reviewSigningSite` and the packed digest helpers.

The Rust `cellscript_artifact_checker::transcript::PackedTranscript` exposes
`chunks`, `descriptor_hash` and `digest`. Descriptors use u32 packed byte
coordinates and preserve the declared length of the domain, including
trailing zeros. Two different descriptors can yield the same digest.
The generated TypeScript builder exposes `signingTranscripts` and
`packedTranscriptDigest(index, packed, input)` for artifacts that use the
operation. Both evaluators require actual argument values and packed bytes.
The site index selects an admitted operation. The caller must independently
bind the provided values to the execution and the correct deployment.

Use `reviewPackedTranscript(index, packed, input)` to compare a wallet
review with a Rust signing request. Match `descriptorHash` against the
request descriptor and `digest` against the message digest, both lowercase
hex without a prefix. Independently match the site, preparation, deployed
executable and policy. The review preserves the order of direct reads,
including repeated and zero-length spans. Its exclusions are the complement
of their union in the packed transaction. Bytes outside those reads may
still affect prefix or suffix computation or another signer's message.
The summary grants no write permission.

The plain descriptor hash uses CKB BLAKE2b-256 over the profile name in UTF-8,
one zero byte and compact JSON. Field order is `personalization`, `prefix`,
`spans`, `suffix`. Local bytes are unsigned decimal arrays. Each span
contains `offset` followed by `length`. The checker hashes the typed Rust
value and the generated SDK reconstructs these fields explicitly.

CSARG and CSPOL encoding and ordinary signing remain unchanged. This profile
does not by itself specify direct messages, arbitrary control flow, CPC key transitions,
or a complete Co-Build, channel or post-quantum signing scheme. Preserve
opaque protocol bytes and use the protocol's signer and final transaction
verification when the required scope cannot be reproduced.

## External Lock message review

The read-only [checker](../crates/cellscript-artifact-checker/src/transcript/resolved.rs)
implements `cellscript-resolved-lock-message-v1`. It reconstructs the input
group from the full Lock Script hash, validates the canonical transaction
and pairs every observed Cell with its actual OutPoint in raw input order.
It accepts up to 256 inputs and 256 witnesses, subject to the
[RawTransaction limits](../crates/cellscript-artifact-checker/src/code_origin/molecule.rs).
The complete transaction, observed outputs and input data together may
occupy at most 16 MiB. The first group witness must exist.

Select one reviewed profile explicitly. No witness parsing heuristic
selects a profile or a domain.

* `SecpSighash {}` uses CKB's default BLAKE2b-256 parameters. It hashes the
  raw transaction hash, the normalized group head, subsequent present
  group witnesses and all extras. Every witness carries its little-endian
  u64 payload length. Only the 65 bytes of a present, exact-width
  `WitnessArgs.lock` become zeros. The other fields keep their exact
  representation. A subsequent missing group witness is recorded separately
  from a present empty one, which contributes eight zero bytes.
* `ResolvedInputs` accepts a 16-byte personalization and an optional
  unframed range within a named witness. It streams that range first,
  followed by the raw transaction hash, each packed input CellOutput and
  its data, then every extra witness. Input data and extras carry
  little-endian u32 lengths. The caller must establish the external
  message layout, uniqueness and scope. An empty selected range and an
  omitted range have distinct descriptors even when the digests coincide.
* `ResolvedGroup` hashes the raw transaction hash, every resolved input
  CellOutput and its data, then the packed `input_type` and `output_type`
  from the first group witness, subsequent present group witnesses and
  extras. Data, each type field and each subsequent witness carry
  little-endian u32 lengths. An absent type field contributes four zero
  bytes. A present empty one contributes `04 00 00 00 00 00 00 00`
  because the inner Bytes count remains part of the field. The complete
  head `lock` field is checked for well-formed encoding and excluded from
  the digest. This permits review before signing. A verifier must still
  require a valid seal and check its encoding, policy and key. Supply the
  exact 16-byte BLAKE2b personalization, including any protocol padding.
* `ResolvedFields` streams one to 32 ordered fields. The 16 MiB message
  cap counts repeated fields and their framing. Use the exact 16-byte
  personalization. Every range is relative to an unframed payload.
  `RawWithoutCellDeps` rebuilds the RawTransaction table with a canonical
  empty CellDepVec and retains all other columns, including header deps.
  It streams the table itself. `Output` selects the packed CellOutput by
  absolute index and `OutputData` includes the little-endian u32 count.
  `LockArgs` reads the selected group's first input Lock arguments.
  `WitnessRange` reads a range in an absolute witness slot. No additional
  transaction hash, witnesses, signers or lengths are implied. The caller
  must enforce any required group cardinality, version, field order and
  rules for excluded dependencies. In Rust, clone the owned profile before
  passing it to multiple reviews.
* `ResolvedSegment` starts with an unframed witness range under a 16-byte
  personalization. Four lists follow in order. Each contributes a u32
  little-endian count, including zero, then the selected items in order.
  Each input contributes a packed CellInput, its resolved CellOutput and
  length-prefixed data. Each output contributes its CellOutput and
  length-prefixed data. Data lengths use little-endian u32. The last two
  lists contribute packed CellDeps and header hashes. There is no implicit
  transaction hash or extra witness. Each interval uses an absolute start
  and count. It must fit its list, and the input interval must contain every
  member of the selected Lock group.

For an append-only exchange, call
[`review_segment_extension`](../crates/cellscript-artifact-checker/src/transcript/resolved/segment.rs)
with both packed transactions and both ordered sets of observations.
The version and dependency lists must match. Inputs, outputs, data and
witnesses must each grow and preserve every previous item byte for byte.
An extra witness may become input-aligned at the same absolute slot.
The check also requires unchanged prior input fingerprints, Lock group,
ordered hash updates and digest. The two descriptors can differ. A matching
digest alone would admit replacement of a seal outside the selected range.
Review each new segment separately. The application must validate the
external layout, range allocation, participant identities, allowed
extensions, deployment and signatures against the final transaction.

For already assembled transactions use
[signing::coverage::review](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/coverage.rs).
Pass a trusted materialization, the exact transaction, ordered observations,
the Lock hash and the profile. The adapter compares output and data
commitments, capacity and OutPoint before returning the review. An unsigned
materialization cannot be reused for different signed bytes. Rebuild from
the exact final transaction and verify signatures and active groups separately.

| Value | Meaning |
| --- | --- |
| `message.digest` | The 32 bytes produced by the selected external message construction. |
| `message.coverage` | Ordered source ranges, frame widths, lengths, normalized payload hashes, input fingerprints and omitted or absent slots. |
| `message.descriptor` | Canonical hash of coverage under the resolved profile. Signer-owned seal bytes can change without changing this hash. |
| `message.packed_hash` | CKB hash of every serialized transaction byte including omitted and normalized fields. |
| `binding` | Canonical hash under `cellscript-bundle-lock-review-v1` of the bundle hash, assurance, chain ID, genesis hash, packed hash, descriptor and digest in that order. |

### Binding the review to a Lock operation

For a directly executed Lock with a generated builder, call
`materialization.signing_sites(&admitted_bundle_hash, artifact_id, manifest_bytes)`.
Use the bundle hash from trusted local admission. The materialization
retains its private builder binding even for frozen, fully assembled
witnesses. A prepared transaction exposes the same lookup. A spawned
child or a missing manifest cannot supply it.

Select the index from the authorized transition, then call
`sites.review_lock(index, tx, materialization, cells, input)` with
`signing::coverage::LockInput`. The bound group supplies the Lock hash.

* `RawWithoutCellDeps` takes no wallet-supplied message settings.
* `Packed { profile, arguments }` compares the selected operation with
  a resolved Lock profile. Both must use the exact same 16 domain bytes.
  A shorter zero-padded equivalent fails. The checker compares every
  framed byte in order across chunk boundaries and requires both streams
  to end together. It also checks the typed operand constraints and digest.
  Each descriptor retains its own source ranges and frame boundaries.

The result keeps the resolved review and operation descriptor separate.
The `cellscript-bundle-lock-operation-v1` binding commits to the resolved
binding, artifact ID, index, admitted operation and operation descriptor
in that order. The raw operation reuses its resolved descriptor. Matching
bytes cannot establish that the selected branch ran, that a signer owns
the given fields or that input observations are live. Check all three
independently. A read-only review grants no signing or write permission.

### Generated wallet review

Every generated TypeScript package exports `reviewResolvedLockMessage`.
Supply the exact packed transaction, an array of observations in absolute
input order, the expected 32-byte Lock Script hash and a reviewed profile.
Each observation has `out_point` (36 packed bytes), `output` (packed
CellOutput) and `data` (unframed payload), all as `Uint8Array`. Array
indices in the returned coverage are absolute. The return value has
the same shape as the checker's `Review` including ordered payload
commitments, group membership, omissions and the normalized digest.

```typescript
const observed = reviewResolvedLockMessage(packed, inputs, expectedLockHash, {
  kind: "secp-sighash"
})
if (observed.descriptor !== approved.descriptor ||
    observed.packed_hash !== approved.packed_hash ||
    observed.digest.some((byte, i) => byte !== approved.digest[i])) {
  throw new Error("Lock signing request changed")
}
```

For a contract that signs the first output, its framed data, a slice
of its Lock arguments and an eight-byte value from the first witness,
select those fields explicitly. Byte order is preserved.

```typescript
const context = reviewResolvedLockMessage(packed, inputs, expectedLockHash, {
  kind: "resolved-fields",
  personalization: Array.from(new TextEncoder().encode("ckb-default-hash")),
  fields: [
    {kind: "output", index: 0},
    {kind: "output-data", index: 0},
    {kind: "lock-args", offset: 0, length: 28},
    {kind: "witness-range", range: {slot: 0, offset: 17, length: 8}}
  ]
})
```

For the default digest of a raw transaction with empty CellDeps use
`fields: [{kind: "raw-without-cell-deps"}]`. Changing only the dependencies
can leave this digest unchanged while changing the packed hash and
the programs available at execution. Recheck the actual dependencies
and verifier identities before accepting the final transaction.

Select `resolved-inputs`, `resolved-group` or `resolved-segment` only
under the corresponding contract above. Supply exactly 16 initialization
bytes as a number array. The SDK checks the canonical containers, all
supplied OutPoints, data and count limits, and replays the selected
ordering from the transaction. It never selects a profile from the
witness bytes. Use the adapter for materialization and assurance binding.

The observed inputs require independent authentication. Review does not
grant write access, prove signature validity or promote a host check into
a Type rule. When intent occurs in an extra and a native entry, the
application must compare the copies unless a deployed program enforces
the relation. External OTX policy and seal verification remain with the
application and deployed Locks. These profiles add no on-chain instruction
or authoring syntax.

### Guest reconstruction with an empty CellDepVec

The `raw-without-cell-deps` site fixes the profile
`cellscript-raw-without-cell-deps-blake2b-256-v1`. Its ProofPlan includes
the version, empty dependency vector and retained suffix. Use
`RawSite::review_lock` in Rust or the generated
`reviewRawTransactionSite(index, packed, inputs, lockHash)` in TypeScript.
These calls resolve the Lock group and use one raw field under
`ckb-default-hash`. The caller cannot substitute another range or domain.
Both return the same descriptor and coverage as that explicit field
review. Compare the site identity separately. An artifact may also
contain a packed site on another branch. Selecting the wrong kind fails,
but the host still has to establish which branch runs and authenticate
the deployed code, resolved inputs, dependencies and witness policy.

The machine contract for `ckb::raw_transaction_hash_without_cell_deps()`
assumes a canonical transaction supplied by CKB. It checks the table
bounds, 37-byte dependency stride, relocated raw offsets and the empty
vector count. A 36-byte prefix precedes a streaming read from the
header dependencies through the end of the raw transaction. Both
syscall failures and short reads are checked. Witnesses do not enter
this digest.

For retained callers the independent checker checks the private
32-byte output region. The machine checks also cover a zero-argument
Lock returning a helper's zero-status comparison, a single-Hash
SHA-256 call with fixed dispatch and compression, and bounded witness
chunk selection when traversed by this proof. The selector checks its
source, full stride extent, Boolean mask, descriptor capacity and local
prefix and suffix. These checks establish the operation and storage
contracts. Selecting the operation that a deployed verifier actually
uses and authenticating excluded dependencies remain separate duties.

## Checking which signing operations ran

A source site can run more than once or be skipped entirely. For example,
a two-iteration loop can read the same four bytes twice and append an
empty span at a different offset each time. Both calls return the same
digest. Their ordered descriptors differ.

The independent checker binds the four transaction hash helpers to the
returning instructions of each typed block, in order. Swapping a fixed
gather with a personalized gather fails with `V2420` even when both
individual counts agree. The fixed gather also triggers the complete
streaming helper and caller memory checks. A successful bundle check
still reports `ckb_vm_evidence = not-executed`.

To compare an SDK request with one concrete execution in Rust, use
`cellscript_artifact_checker::transcript::execution`.

1. Call `Program::admit` with the ELF, metadata, lowering record, source
   map and checker budgets. Keep the program in an `Arc`. The location at
   index `i` binds `sites()[i]` to its helper entry and exact return PC.
2. Call `SigningSites::capture_execution` with that program, the actual
   Script and role, the loaded bytes, the candidate and a call limit.
   This checks the builder's executable, interface, typed semantics and
   entire ordered site list. A standalone observer can use
   `Program::capture` directly and must check its own deployment binding.
3. Feed `Capture::step` every pre-instruction PC and register file from
   the same VM generation. Supply a bounded memory reader that returns
   true only after filling its entire destination. Observe a child's
   program separately. Reject missing steps, program replacement, VM
   errors and cycle exhaustion in the runner.
4. After the execution ends, call `finish` with the same packed transaction
   and one `Expected` per dynamic invocation. For a gather, supply the
   site index and resolved `SigningTranscript` from the SDK request.
   For the raw projection, supply the index, authenticated Lock identity
   and resolved inputs. Compare the returned descriptor and digest to
   the request. Independently verify the Script exit and final transaction.

The observer checks vector widths and contents, frame tags, the exact
personalization length and bytes, ordered positions, helper status and
returned digest. It also checks the guest's `LOAD_TRANSACTION` calls
between each helper entry and return. A gather must probe the size first.
Prefix bytes and length frames occupy space in each 128-byte BLAKE2b
block. The checker uses the remaining space to predict how each packed
span splits across calls. An empty framed span consumes its length field
and requires no payload read. The raw projection reads a 48-byte header,
then streams from the header dependencies up to the witness boundary
after a locally constructed 36-byte prefix.

At each syscall the observer checks the offset and requested length.
At the very next instruction it checks the status, available length and
bytes in guest memory against the captured transaction. Every invocation
reports `transaction_reads` including probes and `transaction_bytes` including
repeated reads. Missing or extra reads, an unfinished call or an observation
error invalidate the capture. Each capture allows 1 to 64 calls and stores
up to 16 MiB of packed transaction bytes. Separate 64 MiB limits apply to
observed reads and to replayed spans plus raw projection inputs. Local
components retain their individual limits. The VM must also have a cycle
limit. These checks add no guest instructions or witness fields.

The [branch and loop tests](../tests/structured_vectors/signing_execution.rs)
compare the stepped VM with the ordinary group verifier and a separate
digest calculation. The observer and its input resolution are trusted.
This is evidence for the given execution. It cannot predict a different
path after a signer changes the witness. Repeat the review for the final
candidate. Whole-transaction authorization, opaque external hashes and
calls outside these four operation contracts require separate evidence.

## Prepared signing sessions

The optional Rust API lives in `cellscript_ckb_adapter::signing`. The
[executable examples](../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions.rs)
use test keys and synthetic resolved Cells. Run them with
`cargo test --locked -p cellscript-ckb-adapter --lib signing_sessions`.

1. Prepare the exact unsigned ProtocolBundle transaction after resolving
   inputs and code dependencies. Pass the transaction, preparation, an
   application `Authority` and an ordered list of 1 to 32 writers to
   `Session::new` for packed plans or `Session::with_inputs` for a plan
   containing resolved Lock messages. Each writer names an owner, verifier, policy, replay
   context, interface, executable, message, seal and optional predecessors.
   The authority must authenticate these values and the complete writer set.
2. Declare the field of every seal. Use `SealField::Lock {}` for a
   nonempty, zero-filled interval relative to the original
   `WitnessArgs.lock` payload. Empty and absent fields provide no space.
   Raw slots require [explicit reservations](#raw-witness-reservations).
   Each placeholder and final seal has a limit of 65,536 bytes.
3. Obtain requests from `ready`. Fixed spans reading another seal wait for
   that writer. Self-coverage, cycles, unknown predecessors and overlapping
   writes reject. With variable-length seals, use the logical witness
   selectors below for reads inside the witness vector. A read of the
   transaction size waits for all variable-length writers.
4. A request identifies the exact preparation and ordered plan, writer,
   resolved transcript, descriptor hash, tagged signing message and
   predecessor seal commitments. The protocol
   determines the message actually signed. Session identifiers are host
   coordination data and confer no cryptographic replay protection by
   themselves. Check each response with `submit`. A failed stage leaves
   the prior candidate intact. Rebuilding applies edits in descending offset
   order within each payload and rechecks every signature.
5. Save a [checkpoint](#resuming-a-session) and keep its latest commitment
   separately. For an extension, prepare the new
   transaction independently. [Review the proposed import](#reviewing-an-extension)
   before asking for permission to reuse specific responses. The application
   must check the old and new transactions and reject unauthorized extensions.
   Request new signatures for remaining writers.
6. Call `finish` after every response has been accepted. Keep the returned
   [final transaction and receipt](#final-transaction-and-receipt)
   together. The application must verify every active Script group,
   including any external verifier. Node execution is a separate step.

Use external construction and explicit verification for opaque signers,
unreserved writes and unsupported operations. The adapter has no implicit
authority provider.

### Collecting independent responses together

Use [`Session::submit_parallel`](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/parallel.rs)
when the application wants a set of replies to take effect together.
Collect any nonempty subset of `ready()` in any order. The adapter checks
the complete set against the live requests before writing. A repeated
writer, stale request or invalid length rejects the set. Two independent
writers can be ready at the same time even if their earliest scheduled
waves differ. A writer unlocked by a response in this set must wait
for a subsequent submission.

The adapter stages each edit in delivery order on a private candidate,
including any changes to framing and prior seal positions. It rechecks
the earlier approvals at every step. A failed check discards the staged
candidate and leaves the previous responses and checkpoint intact.
Callback side effects outside the session are the application's
responsibility. Store the new checkpoint only after successful return.

`ProofSession::submit_parallel` requires the common proof alone before
selection. Later sets must preserve the selected route at every
intermediate edit. For CPC, the policy members can return together.
Obtain the wallet request from the resulting transaction, then submit
its response separately. Final application verification and node
admission still require their own steps.

### Raw witness reservations

An ordinary SDK unlocker keeps every raw slot frozen. A signing session
can fill fixed, disjoint, zero-filled ranges in a raw group head. It
never infers the field from a successful WitnessArgs parse.

1. Give each writer a `SealField::Raw` with the same Lock artifact ID,
   application layout hash (`schema_hash`), signing domain and hash of the
   entire unsigned slot (`commitment`). Count offsets from the first payload
   byte, excluding the outer Molecule Bytes count. Set minimum, maximum and
   placeholder to the same positive width.
2. Call `raw_seal_schema(slot, &writers)` with the complete ordered plan.
   Use its result as both the raw witness schema hash and the exclusive
   claim ABI. This digest binds the slot, writer indexes, owner, verifier,
   policy and seal declarations including the exact offsets. A different
   reservation requires a fresh bundle. The claim must be the only claim
   on this slot and must belong to the direct Lock group at its first
   input. A shared read keeps the entire slot frozen.
3. Use a builder-bound `SigningPlan::Lock` with a resolved fields, inputs
   or segment profile. Supply live Cells to `Session::with_inputs`. The
   application must approve the exact transcript and layout, authenticate
   every response and check execution of the signed candidate. The layout
   digest alone authorizes no writer. The original commitment continues
   to identify the unsigned slot.

A logical `Read::Seal` can depend on a raw writer. It selects only the
final seal, excluding neighboring bytes. See the
[raw session tests](../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/raw.rs).

### Final transaction and receipt

`Session::finish` and `ProofSession::finish` consume a complete session.
The adapter resolves the authorized requests again and walks every witness
from the beginning. It compares each seal to the accepted response, every
intervening byte to the unsigned payload and both Type fields to their
original values for Lock writers. It also checks the raw transaction and
untouched slots. Only after these checks and a successful
`Authority::verify_final` does the caller receive a `Finalized` value.
The application supplies that verifier and remains responsible for its
coverage of all business rules and signatures.

The [receipt](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/finalization.rs)
uses `cellscript-signing-receipt-v1`. It binds the selected session,
an optional proof session and route index, the admitted materialization,
assurance, chain, bundle, raw hash and both full serializations by hash.
Approvals are ordered by writer even when signatures arrived in a different
order. Each row contains the original reservation, the actual payload and
packed transaction offsets, the final length, the seal hash, owner,
verifier, executable, request commitment, descriptor and predecessor
commitments. The request commitment uses the checkpoint's request domain.
The receipt omits signatures and direct messages. Compute
`receipt.commitment()?` over the ordered receipt under its schema domain.
Protect this commitment separately if using it for later comparison.

```rust
let signed = session.finish()?;
let receipt = signed.receipt();
let commitment = receipt.commitment()?;
let executed = adapter.dry_run_signing_session(&signed, &materialization)?;
assert_eq!(executed.evidence().signed_serialized_transaction_hash, receipt.signed_serialized_transaction_hash);
let accepted = executed.test_tx_pool_accept()?;
assert_eq!(accepted.evidence().fee_shannons, materialization.fee_shannons);
```

Both RPC adapters take the original materialization and the opaque
`Finalized` value. The adapter checks the admitted materialization before
dispatch and sends only `signed.transaction()`. The result reports aggregate
cycles for the node's execution. It grants no pool acceptance or commitment.
Consuming the value with `into_transaction()` extracts the CKB transaction
for an application-owned handoff. A serialized receipt cannot recreate
the local value. Ordinary SDK unlockers must still leave frozen slots intact.

### Submitting an authorized transaction

Preparation captures a private commitment over the admitted materialization
and every public field of the ready-to-sign record. Session construction,
proof route selection, CPC planning, prepared builder lookup and SDK
unlocking check that commitment before dispatch. Editing the network,
assurance, resolved input count or verified dependency count invalidates
the preparation. A new preparation still has to pass the extension policy
before reusing an approval.

The [RPC stages](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/node.rs)
retain the client, transaction, signing receipt and admitted materialization.
Each stage compares the connected chain ID and genesis hash with the
preparation before sending transaction bytes. `Executed::test_tx_pool_accept`
consumes the dry-run result and compares the node's fee with the resolved
transaction fee. Read the separate cycle counts through
`accepted.execution().evidence()` and `accepted.evidence()`.

Persist the exact signed bytes, receipt commitment and transaction identity
before invoking `accepted.submit()?`. This consumes the local pool acceptance
and sends the retained transaction. A successful reply must identify the
original raw transaction hash. It still requires confirmation. If the reply
is lost, follow the original hash before deciding whether to retry.

Pass the returned submission and original materialization to
`adapter.wait_for_protocol_bundle_confirmation` with the required depth,
attempt limit and polling delay. The RPC adapter checks the committed
transaction body at the first observed inclusion and again after reaching
the requested depth. It recalculates both the raw hash and the hash of the
complete packed transaction, including witnesses. A missing body or a
different witness cannot confirm this submission. The confirmation records
the observed depth and any reorgs seen while polling.

### Recovering an interrupted submission

Use `accepted.submit_with_recovery(&mut recovery, persist)` after binding
the same candidate to `ProtocolBundleRecovery`. The tracker compares the
preparation and materialization to the finalized session. It retains the
local pool response, the exact transaction and the signing receipt
commitment. It never treats a protocol-owned raw seal as an SDK Lock edit.

The persistence callback receives a `RecoverySubmissionSnapshot`. Store
its identity and both packed transactions, protect `snapshot.commitment()?`
separately, and return the protected commitment only after durable storage
succeeds. This is the recovery identity commitment. It covers the signing
receipt commitment, operation intent, attempt, policy, network and both
transaction hashes. A receipt commitment by itself cannot acknowledge
persistence. The library cannot prove the durability of a caller's store.

Persistence failure leaves the tracker signed and the send unattempted.
Only the original approval and admission can retry persistence. After
dispatch starts, a transport error or a wrong reply hash leaves the
tracker in `SubmissionUnknown`. Follow the original transaction. Restoring
a [v2 journal](CELLSCRIPT_FINANCE_RECOVERY.md#durable-original-attempt-journal)
creates an observer with no signing or submission methods. It checks the
signed witness bytes both on inclusion and on the recheck after reading
the chain tip. Losing a reply never authorizes a replacement.

### Resuming a session

Use `session.progress()?` to recheck authorization, accepted signatures and
outstanding requests. The result describes the packed candidate, including
its witnesses. Each writer is waiting for predecessors, ready or accepted.
The session is unsigned, partially authorized or awaiting final verification.
A failed recheck returns an error. Only `finish` runs the application's final
verifier. Externally constructed transactions stay outside this workflow.

Save `session.checkpoint()?` after a successful submission. Store its
`bytes` privately. They include signatures. Protect the latest `commitment`
in an independent authenticated store with rollback protection. Accepting a
hash from the same untrusted file would allow an older valid checkpoint
to replace a later one.

Rebuild the original preparation, writer plan and live observations.
Call `fresh.resume(&bytes, &expected_commitment)?` on that empty session.
The adapter checks the byte budget and commitment before decoding. It
reconstructs each request from the evolving transaction in acceptance
order, compares its commitment, verifies the seal through `submit` and
checks the final packed candidate hash. No progress flag grants approval.
The checkpoint format rejects bare response arrays.

The [checkpoint record](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/checkpoint.rs)
uses compact JSON and lowercase hex seals. The checker hashes the exact
record bytes under `cellscript-signing-checkpoint-v1` and each complete
request under `cellscript-checkpoint-request-v1`. Both use the checker's
domain separator followed by a zero byte and the serialized value. A
change to the session identity requires a new preparation. Use the
extension review below for any approvals the protocol permits reusing.

### Reviewing an extension

Call `next.preview_extension(&previous)` on a fresh preparation. The
[Rust adapter](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/import.rs)
checks the chain and artifact assurance, replays the previous approvals and
tries each transferable response in acceptance order on a temporary copy.
The live sessions stay unchanged. Authorization and verification hooks
must support repeated calls without side effects.

The proposal binds both session identities and three hashes of complete
packed transactions, including witnesses. These identify the previous
candidate, the new unsigned transaction and the candidate with every
eligible approval retained. The proposal lists removed writer positions
and, for every new position, the owner, verifier, permitted Lock edit,
predecessors and disposition. Positions are stable identifiers within
each ordered writer list. Moving a writer requires a new approval.

An eligible response preserves the exact declaration, coverage, message
and predecessor commitments. A new or unsigned writer still needs a
signature. Changed declarations, seal reservations, resolved coordinates,
messages and dependencies have distinct reasons for collecting a new
response. A missing predecessor blocks later approvals. For example,
appending one extra witness shifts an earlier packed seal read by four
bytes in the Molecule offset table. Its signature can cover the same
message while its coverage descriptor has changed. A resolved segment
requires the [signed prefix procedure](#appending-a-signed-segment).

Pass the reviewed plan to `next.extend_from(&previous, &plan, permit)`.
The adapter recomputes the proposal and rejects any disagreement before
asking for permission. The callback receives both sessions and the fresh
proposal. Review the exact edit, deployment, authority and replay policy,
then return a `BTreeSet<usize>` of explicitly approved writer positions.
Every selected writer must be eligible and every predecessor must be
selected. An invalid selection rejects the whole import. An empty set
keeps the unsigned transaction. A subset can produce a different candidate
from the maximal proposal. Inspect the resulting `candidate()`, call
`ready()` for outstanding signatures and use `finish()` for final checks.
The serialized proposal alone conveys no permission or chain evidence.

### Proof-dependent signing

[`ProofSession`](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/proof.rs)
coordinates a single proof decision for a prepared transaction. The
application implements `ProofAuthority` and the ordinary `Authority`
checks. A wallet must authenticate the policy, its route order, the
deployment, and the proof verifier. Session hashes identify requests.
They do not change the bytes signed by an existing protocol.

1. Call `ProofSession::new(authority, preparation, unsigned, cells)`.
   The application derives two to 32 distinct, ordered plans. Each
   plan includes the same proof writer at position zero and one or
   more subsequent writers. All plans undergo the ordinary writer,
   layout, dependency and authority checks. Every subsequent writer
   must depend directly on the proof. Use a transcript read when the
   message includes the proof bytes. Use an explicit `after` edge
   when the protocol only requires ordering.
2. Call `ready()`. Only the common request is available. Its identity
   commits to the ordered list of admitted session identities under
   `cellscript-signing-proof-routes-v1`. The proof writer and its
   resolved request must agree across all plans. For a policy Type
   with one verifier per hash, run `review_first` on every alternative
   before dispatching this request.
3. Call `submit(response)`. After verifying the proof on the candidate,
   the application selects the unique applicable plan. Requests on
   that route bind the common identity and the selected plan identity
   under `cellscript-signing-selected-route-v1`. Each carries the proof
   seal hash in its predecessors. The ordinary message resolver sees
   the actual candidate. A later edit that changes the decision fails
   before the adapter stores the edit.
4. After proof acceptance, `checkpoint()` records the selected session.
   Authenticate its latest commitment externally. On a fresh session,
   `resume(bytes, commitment)` verifies the proof again and replays
   every approval against the derived route. Saved route identifiers
   can only constrain this decision.
5. At `finish()`, the application must verify the complete policy on
   the candidate, including any unused slots. It must enforce the same
   rule wherever a transaction can be submitted outside the coordinator.
   A policy with no transaction-level enforcement cannot rely on a host
   session identifier to enforce authority.

The [host controls](../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/proof.rs)
cover two proof keys, changing signer counts, changed and unchanged
messages, rollback and replay. All nine host cases passed, including
the import controls. The [conditional Type comparison](reports/0.40/SIGNING_TRANSCRIPT.md#authoring-v17-acceptance)
executed both proof choices on CKB-VM. The deployed CPC policy
requires unanimous approval and has separate node evidence.
Multiple nested decisions and discovery of unlisted writers remain
outside this interface.

#### Reviewing a proof-selected policy in the generated wallet

For a single Data2 Type input with a standard secp wallet, the generated
TypeScript builder can replay the ordered policy in the
[conditional Type comparison](../tests/support/proof_routes.rs).
The first message covers the raw transaction. Each subsequent Type
message additionally covers every previous encoded proof in order,
including any four-byte length words. Each call has its own
personalization, prefix and suffix. The proofs occupy consecutive
reservations from the start of a dedicated extra Lock in slot one.
A shorter route retains the unused zero suffix. The wallet covers
the whole extra witness and the normalized group head.

1. Run `review_first` locally. Before accepting a reply, call
   `session.wallet_binding(&preflight)`. Authenticate the entire
   serialized `cellscript-proof-wallet-v1` binding to the wallet.
   It commits to the unsigned proposal, input output and data, Type,
   wallet, common request and ordered session and layout hashes.
   The binding cannot replace a locally admitted preflight.
2. Supply the wallet's own ordered `ProofSigningCall` lists. The
   generated builder recomputes each layout under
   `cellscript-proof-wallet-layout-v1`. The committed array contains
   one tuple per call with its site index, native CPC member, original
   placeholder width, personalization, prefix and suffix. The wallet
   converts canonical key and verifier hex strings to byte arrays.
   Reordering or substituting any of these inputs invalidates the review.
3. Call `reviewProofSigning({packed, spent, binding, routes}, replies, verify, select)`.
   Begin with an empty list. Every subsequent reply supplies the
   previous pending request's `id` in `request` and the complete encoded
   `seal`. Keep replies in signing order. The wallet reconstructs the
   original and selected session IDs and the native request commitment,
   including the descriptors and hashes of predecessor seals.
4. The trusted synchronous `verify(signer, digest, proof)` checks the
   algorithm, key and signature against the intended verifier. It
   receives the unframed proof. Exactly one distinct first member must
   verify. The trusted `select(candidate, firstSeal)` determines the
   route from the actual packed candidate and full encoded proof.
   The route must name the verified member and stay unchanged after
   every later edit, including the wallet seal. Both callbacks receive
   copies. Keep their policy inputs independent of the replies.
5. Only `assembled` exposes the packed transaction. Use the retained
   preflight for native execution reviews and run final group verification
   before submission. The wallet alone cannot prove which calls ran.

The [wallet control](../tests/support/proof_routes/wallet.mjs) compares
the generated requests, candidates and signed bytes with native replay.
It uses signature triples already checked by the native fixture. It
does not implement an independent signature algorithm. The comparison
includes the changed group head during extension.

#### Extending a proof-dependent session

Use `progress()` to follow the current transaction. Before proof
verification the reported identity is the common session, with one
ready writer. After verification the selected session reports each
writer's state. A complete set still awaits final verification.

Call `next.preview_extension(&previous)` with a fresh destination and
a source that already has a verified first proof. Both sessions must
use the same network and artifact assurance. The
[review](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/proof/import.rs)
binds the prior route, prior session, destination common session and
the three packed transaction hashes described above.

* Changing any declared writer in any alternative, including reordering
  the alternatives, gives `ProofPolicyChanged`. The common proof must
  be renewed even when the old decision would avoid the edited route.
* The adapter reconstructs the common request on the destination and
  verifies the old proof on a private candidate. If it selects a
  different admitted route, the disposition is `ProofRouteChanged`.
  An invalid proof or an unknown selection aborts review.
* When the proof needs renewal, the only review entry is writer zero,
  `selected_session` is absent and the proposal retains no bytes.
  Otherwise, the adapter checks the selected route's remaining responses
  in original acceptance order. A later approval can need renewal even
  when the first proof remains valid.

Call `next.extend_from(&previous, &plan, permit)` after reviewing the
change. The callback can inspect `preparation()` and `unsigned()` on
both sessions. Choose an explicit subset containing every predecessor,
including writer zero for any later approval. The adapter replays that
subset through proof verification and route selection. An empty selection
leaves the decision open. Save a new checkpoint only after the destination
has a verified proof. Repeat the applicable execution reviews on the new
candidate and call `finish()` before submission.

The [extension fixture](../tests/support/proof_routes/extension.rs) changes
four bytes in the wallet's `input_type` while preserving the locations
of all Type seals. For both packet layouts and both builder modes, the
session rejected the old wallet signature, retained the eligible Type
approvals and accepted a new wallet signature. The VM verified the
resulting transaction on both routes. This separation depends on the
specific coverage of both participants.

#### Reviewing the common request

[`ProofSession::review_first`](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/proof/execution.rs)
checks the common request before a proof selects any signers. The
authenticated policy supplies one `ProofProbe` per alternative in
the same order as `routes`. Each control contains the route's full
ordered call list, a distinct encoded first seal and a `ProofRejection`
with separate nonzero verifier and policy exits. Choose a control that reaches the intended
verifier with a recognized key and an invalid signature.

The adapter checks every route's writer identities, bounds, operation
sites and first request before calling the observer. The independent
checker's `Site::check_signing_shape` also checks each later writer's
hash profile, frame order, and available typed constraints on the domain,
prefix, suffix and span count. This step uses the reserved widths and
does not compute an approval digest. Actual offsets, lengths and dynamic
locals still need a check on the candidate at each stage. For each control
it inserts the first seal into a disposable copy of the transaction,
resolves the request again, and requires one matching hash and child
load followed by the predicted Type rejection. The policy is queried
again after observation. A partial set of results is never returned.
Neither the selector nor a signer receives the controls. The original
candidate and approvals stay unchanged.

Keep the returned `ProofPreflight` locally. Its `request()` identifies
the common request and `reviews()` exposes the ordered VM reports. It
retains the admitted deployment and the complete call list of each
alternative. A report or a saved checkpoint cannot recreate this value.
After a restart, run the common review on the fresh session before
resuming the checkpoint. A new preparation requires a new preflight,
even if the common message digest and the selected keys are unchanged.

These observations cover the common request on the supplied controls.
They cannot establish which route an actual signature will select or
whether a later call will execute. Always verify the real proof and
review its selected route separately.

#### Execution review after the first proof

[`ProofSession::review_type`](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/proof/execution.rs)
checks a Type with one packed hash followed by one hex4 verifier call
per member, in writer order. An optional final standard secp256k1
wallet must cover every policy seal in extra witnesses. The existing
unanimous CPC transition has a different call sequence and retains its
own execution review.

Pass the retained `ProofPreflight` to `review_type`. The selected
session's verified first request must match the request in the preflight.
Resolve one `ProofCall` for every Type writer using the verified proof
and the deployed policy. The first member identifies the key that
supplied the common proof. Later members must match the individual
writer identities. The entire sequence of sites, keys, algorithms,
encodings and verifiers must match the selected alternative, including
calls beyond the current execution prefix. The observer cannot choose
the sites. The SDK repeats the decision after observation.

* `Approval` takes a ready request, its complete encoded probe seal
  and the expected pair of exits. The adapter replaces the reservation,
  rebuilds the enclosing lengths, rechecks prior approvals and derives
  the pending request again. The policy must select the same route and
  calls on the live candidate and on the actual probe before and after
  observation. An invalid frame fails before observation.
  The exact prefix of approved members must reach the next verifier,
  which receives the decoded proof without its framing.
* `Wallet` checks the successful Type on the candidate about to be
  signed by the wallet.
* `Signed` checks the successful Type on the complete candidate.
  Call `finish()` to verify all active Script groups. A Type trace
  alone conveys no authorization, chain inclusion or finality.

Feed every root instruction to `VerifierTrace::step` and every successful
child load to `VerifierTrace::child` with the process ID, actual ELF
and unmodified loader arguments. Report each normal child exit to
`VerifierTrace::child_exit` with the same ID. A suspended child has no
exit yet. This sequential profile requires a fresh nonzero process ID
and one matching exit before the next hash. Every approved verifier
must exit zero. Only the pending verifier can return the prescribed
failure. The fixture pins verifier exit 1 and Type exit 113 separately.
The observer must identify the deployed group, cover
the entire VM execution and compare with the ordinary Script verifier.
The SDK checks the verifier hash and exact lower-case hex encodings of
the algorithm byte, decoded seal, digest and 20-byte key identifier.
Child loads must follow each completed hash in sequence. Ignoring an
observer error, dropping a call or retaining the trace fails review.

The [fixture](../tests/support/proof_routes.rs) builds a separate
[policy Type](../tests/support/proof_routes.cell.in). Its 288-byte
packet contains three 96-byte BIP340 slots. The first key selects
the approval domain and whether a third signature is mandatory.
The single-approval branch requires the unused slot to be zero.
The fixture compares final transaction bytes across both builder
modes and swaps extra witnesses under a stale wallet signature.
An isolated Type replay checks the last slot independently of the
wallet.

The [mixed policy](../tests/support/proof_routes_framed.cell.in)
retains both BIP340 endpoints and replaces the middle reservation
with a four-byte little-endian length, a 33-byte compressed public key
and a canonical low-S DER ECDSA signature. The control takes 45 bytes,
the unsigned reservation takes 96 and a signed frame can occupy up to
108. The third signer commits to the complete frame, including the
length. The wallet commits to the full extra WitnessArgs. The fixture
rebuilds each digest from packed CKB fields, restores each checkpoint
and checks a changed length in the Type group separately from the
wallet. Both policies passed the [v17 VM comparison](reports/0.40/SIGNING_TRANSCRIPT.md#authoring-v17-acceptance).

The [same-key policy](../tests/support/proof_routes_same_key.cell.in)
holds the common signer, raw transaction, message domains, seal lengths
and three required approvals fixed. After checking the first BIP340
signature, the Type uses the low bit of the first byte of its R encoding
to select one of two authorized approvers. Both paths use the same
`approve-v1` hash site. That message includes the exact first seal.
The last approver signs over both earlier seals. The standard wallet
then covers the extra WitnessArgs.

The [test signer](../tests/support/proof_routes/same_key.rs) deliberately
produces both choices. This bit is under the signer's control. The fixture
grants the first signer authority to choose either approver and always
requires the last signer. It provides no unbiased sampling guarantee.
The wallet authenticates one distinct first member and calls its trusted
selector to distinguish the two routes. An inconsistent initial selector
cannot replay the pending approval for the other route. Changing the
decision after a later reply also fails. The Type independently checks
the selected key even if a different signer and all later signers have
signed the corresponding messages.

The VM case uses the [pinned Co-Build child](https://github.com/CellScript-Labs/cellscript-cobuild/tree/8ddf689c29bc03e29772634fa0f367fe4e5c139d/research/framed-cpc/verifier).
Set `CELLSCRIPT_CPC_VERIFIER_ELF` to the release `cpc-verifier` built
for `riscv64imac-unknown-none-elf` with the locked manifest and Rust
1.97.1. The fixture pins the CKB data hash
`1f55dc1cee96cfee4022a0ce9a6808c4d6056c460625b6f009a529d3c872f1f3`.
Use Node.js 22 with TypeScript stripping for wallet replay. Run the
VM cases with
`cargo test --locked -p cellscript --test frozen_interface proof_routes:: -- --include-ignored --skip proof_routes::node::`.

The [node tests](../tests/support/proof_routes/node.rs) launch a disposable
integration chain for each packet layout. Use the clean integration template
and executable from the [pinned CKB revision](../scripts/ckb_acceptance_pin.json).
Set `CELLSCRIPT_CKB_REPO` and `CKB_BIN` when these are outside the sibling
CKB checkout and its default build directories. Keep the same verifier
and run
`cargo test --locked -p cellscript --test frozen_interface proof_routes::node:: -- --ignored --nocapture`.

The native signer initializes the Type. The generated wallet requires a
resolved Type input and rejects the untyped funding Cell. Once that Type
exists, the fixture spends it twice. The last spend changes four bytes
in the head witness and restores the approved Type proofs before asking
the wallet to sign again. A [fresh wallet process](../tests/support/proof_routes/node/restart.rs)
reads the live inputs and dependencies, repeats admission and the first
proof review, then restores the checkpoint and checks the Type execution
before signing. The parent supplies the expected commitments separately
and verifies the returned response. The [acceptance record](reports/0.40/SIGNING_TRANSCRIPT.md#conditional-signing-on-local-nodes)
distinguishes candidate admission from inclusion in a block.

Keep the original builder manifest and admitted artifact files with the
proposal. The compiled-source path also needs the locked package at its
recorded location. Compiling the same source under a different absolute
path can change `source_units`, the metadata and the builder identity
even when the ELF and transaction bytes agree. A different identity
requires a new preparation. For an independent bundle, copy the original
ELF, metadata, lowering record and source map together and repeat admission.

### Reviewing a signing schedule

Session identity uses `cellscript-signing-session-v9`. It includes the
ordered writer plans, their derived dependencies and size bounds, and the
canonical hash of the admitted materialization under
`cellscript-signing-materialization-v1`. Rebuild preparations and plans
together. Both the writer's `SigningPlan` and the request's
`RequestTranscript` carry a required `kind` and `value`. The two kinds
are `packed` and `lock`. Responses from earlier sessions cannot be imported.

Call `Session::schedule()` or `ProofSession::schedule()` for a fresh wallet
review. The same index selects a writer, its step and its status in
`progress.writers`. Each step lists direct predecessors and the earliest
zero-based wave in which it can run. Only the current ready set determines
dispatch. A pending approval on an independent path never blocks another
wave. Before proof selection only the common writer is visible. All
alternatives must pass admission before the wallet sees that writer.
After selection the review exposes only the chosen route. Recompute this
review locally after each edit. A serialized schedule grants no authority.

The [schedule](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/schedule.rs)
includes `placements` in writer order. Each placement describes a seal
in the exact transaction identified by `progress.candidate`. Compare
positions only alongside that hash and the current writer states.

| Field | Coordinate or value |
| --- | --- |
| `reservation` | Original witness slot, field, payload offset, placeholder width and final width bounds |
| `unsigned_packed_offset` | First byte of the original placeholder in the packed unsigned transaction |
| `payload_offset` | First byte in the current Lock payload or raw witness |
| `packed_offset` | First byte in the current packed transaction |
| `length` | Current encoded width, including any proof framing |
| `seal_hash` | CKB hash of the encoded approval, or `null` while the reservation is unfilled |

All offsets start at zero. If a one-byte placeholder in witness zero grows
to 64 bytes, an unchanged approval in witness one moves forward 63 bytes
in the packed transaction. Its payload offset and seal hash stay fixed.
An application can accept a seal with the same bytes as the placeholder.
The candidate hash alone then cannot show whether the writer responded.

The [reconciliation pass](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/finalization.rs)
walks original and current witnesses in physical order. It checks each
gap, unfilled reservation, accepted seal, unowned field and suffix.
Before a proof selects a route the pass permits only the common writer.
Finalization uses the same positions and requires all responses plus
the application's final verification. Reviewing a schedule never runs
that final verification or submits a transaction.

`input_bytes` measures the complete input before hashing. Count prefix,
suffix, each length word and each occurrence of a read. Personalization is
a hash parameter. A whole witness retains its header widths and replaces
each placeholder by its declared final minimum or maximum. A direct
message must fit 65,536 bytes throughout that interval. A mandatory shrink
can admit a plan whose placeholder stream would exceed the limit.
For a resolved Lock the packed transaction and observed input Cells must
fit the checker's 16 MiB budget even if all growing seals expand before
any shrinking seal is filled. This conservative bound also applies when
the dependency order would force a shrink first.

### Resolved Lock writers

Use `SigningPlan::Lock { lock_hash, profile }` and call
`Session::with_inputs(authority, preparation, unsigned, cells, writers)`.
Supply all live Cells in transaction input order, including inputs owned
by other groups. The checker resolves the exact Script group by its full
Lock hash. The adapter checks the OutPoints, capacities, packed outputs
and data against the preparation. The writer's slot must be the first
input of that group. The authority must still authenticate the observation
source, deployment, profile, keys, algorithm and allowed edits.

The [dependency rules](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/lock.rs)
follow the checker's ordered updates. A group continuation or an extra
witness waits for all writers in that slot. A range waits for overlapping
edits and for any writer that can resize the selected witness. Overlap
includes all positions a fixed seal can occupy after earlier edits. The
range must fit even the shortest admitted witness. A resize can
change the table header as well as later fields. Selecting a different
witness by slot survives movement of the entire witness. Self-dependencies
and cycles reject before the first request.

The secp256k1 profile normalizes one fixed 65-byte Lock field. A resolved
group message excludes the entire head Lock and reads the input and
output type fields independently. Disjoint writers can fill this Lock
in either order even if their proof widths change. Signature verification
must still enforce the protocol's complete proof encoding and threshold.

For a Lock request, `RequestTranscript::Lock` contains the full ordered
coverage from the independent checker. Compare it, the descriptor and the
digest with the generated SDK's `reviewResolvedLockMessage` on the same
transaction and resolved inputs. The packed transaction hash may change
when another writer fills an excluded seal. The session replays the
coverage and digest before accepting that edit, on restoration and at
completion. A change to recorded input identity or coverage requires a
new approval even when the digest is equal. An exact signed prefix can
use the following separate approval procedure.

### Appending a signed segment

Prepare both transactions independently and restore the previous responses
with `resume`. All writers of the prefix must have signed. Each must use
`ResolvedSegment`. Call `next.preview_segment_extension(&previous)` before
wallet dispatch. The returned plan identifies the two sessions, old and
new descriptors, retained digests and every writer still needing approval,
including writers blocked by a dependency. Preview replays both authorities
without changing either session. Their verification hooks must support
repeated checks without side effects.

Call `next.extend_segments_from(&previous, permit)` to repeat the review.
The policy callback receives the previous session, staged candidate and
recomputed plan. Compare it with the approved plan and check the actual
participants, deployed verifiers, chain, fee and settlement terms. A refusal
discards the staged candidate. An accepted prefix stays in place. Use
`ready`, `submit` and `finish` for the remaining approvals and final checks.

The mechanism requires matching chain and artifact assurance, unchanged
prior writer declarations and predecessor commitments, and at least one
new writer. New writers can only edit appended slots. The checker compares
the signed transactions, including omitted fields and seals, under the
[append rules](#resolved-lock-writers) and rechecks the ordered updates.
The general `extend_from` skips segment responses even when an edit leaves
their descriptor unchanged. Start fresh for a changed prefix.

For an external layout call `reviewResolvedSegmentExtension(prior, priorCells,
extended, extendedCells, lockHash, profile)` in either generated SDK.
The two returned reviews correspond to the Rust checker's
`review_segment_extension`. This function cannot approve reuse or edit a
raw slot. The external driver still owns the codec, signature and final
execution checks. Prepared sessions can only fill explicitly authorized ranges.

### Reads across changing witness sizes

A packed writer wraps its [Transcript](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/reads.rs)
in `SigningPlan::Packed`. The ordered reads are part of the authorized
plan. Use `request.packed_transcript()?` to obtain the concrete transcript
for independent replay. A resolved Lock request rejects that operation.

| Read | Bytes and prerequisites |
| --- | --- |
| `Packed { span, frame }` | An absolute range. When a seal can resize, the range must end before or at the witness vector start. |
| `Witness { slot, frame }` | A complete witness payload without its Molecule Bytes count. Wait for all writers in it and earlier slots that can move its start. |
| `Seal { writer, frame }` | A named writer's final lock bytes. Wait for that writer and any preceding variable-width seals that can shift its position. |

For each read, `Frame::Raw` emits only the payload. `Frame::U32Le`
and `Frame::U64Le` emit the current payload size in the named width
immediately before that payload. Every read retains its own frame,
including repeated and present-empty witnesses. A seal length uses
the final response width even when the placeholder was shorter. A
missing witness or omitted frame rejects.
A standard wallet can supply the transaction hash and the framed,
zero-normalized group head as a prefix and select each extra witness in
order with `Frame::U64Le`. The application verifies the exact group,
normalization, presence rules and any other required group reads.

`Mode::Blake2b256 { personalization }` returns a tagged digest.
`Mode::Direct {}` returns the exact concatenated bytes with a 65,536-byte
limit including frames and repetitions. The application chooses and
authenticates a verifier for that contract. Calling `message.digest()`
on a direct message fails even when the message has exactly 32 bytes.
The two modes share the 32-read limit and independent 256-byte prefix
and suffix limits. The hashing mode accepts at most 16 personalization
bytes. The declared length remains part of its identity.

`SigningTranscript::evaluate` in the standalone checker and
`reviewSigningMessage(packed, transcript)` in every generated TypeScript builder
recompute the tagged message. Compare both the message and descriptor
with the request from the authorized session. Plain unframed BLAKE2b
uses the packed operation descriptor for comparison with an admitted
hash site. All other requests use `cellscript-resolved-signing-message-v1`
over mode, ordered frame and span pairs, prefix and suffix. These are
host operations. They cannot establish that a guest reconstructed an
external signing rule, authorized a writer or verified its signature.

The session checks the initial layout and re-resolves reads against the
current serialized transaction before dispatch and after each response.
A changed coordinate invalidates an imported response even if its message
is identical. Empty witness payloads occupy an explicit zero-length read.
An absent slot rejects. A read of a resizable writer's own output or a
cycle of structural dependencies rejects before dispatch.

## Cryptographic Policy Cell rotation

The CKB adapter's [CPC module](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/cpc.rs)
implements a native unanimous rotation profile for [#145](https://github.com/CellScript-Labs/CellScript/issues/145).
A CPC is a Cell whose Type controls changes to a set of signing rights.
The stable authorization identity is the full hash of the deployed Type
Script. One input funds one successor with the same capacity and Lock.
This profile uses a data2 Type. An origin has empty data and no Type.
The application and the Type must enforce a unique origin, the permitted
initial keys and the admissible transitions.

The versioned message is BLAKE2b-256 with personalization
`cs-cpc-auth-v1`. Stream the 32-byte Type Script hash, then the entire
Molecule RawTransaction. The descriptor reads one packed range starting
at byte 12. The same transaction commits to the previous OutPoint, all
dependencies, the successor Type and its data. Replacing a policy consumes
its predecessor. A new revision must be exactly one greater, with no wrap.
The CPC message excludes witnesses. A separate input Lock can sign the
extra witness after the CPC writers finish. Each verifier must explicitly
support this exact 32-byte prehash. Use a different contract for a direct
message, a different prehash or a historical signing convention.

1. Authenticate the deployment and input. Call
   `preparation.signing_sites(&admitted_bundle_hash, artifact_id, manifest_bytes)`
   with the hash from local bundle admission and the generated manifest
   for that assurance mode. The report cannot supply its own trust root.
   The adapter checks the manifest commitment and matches the executable,
   interface and typed semantics. Pass the result as
   `Transition::signing_sites`. `SigningSites::packed_type_sites` returns
   the ordered operations in the selected Type action. The policy can
   branch between distinct callers. Every caller must declare the same
   exact raw transaction span, prefix width, empty suffix and domain above.
   Repeated locations, raw Lock projections and mixed message contracts
   fail before the first request. The application still verifies that the
   deployed policy enforces the prefix value and uses the digest.
   Each new preparation, including a change of witness reservations,
   needs its own binding. Pass a materialization, original
   policy Type, interface identity, live Cell observation and any pinned
   one-way algorithm replacement to `Transition::resolve`. The adapter
   checks the prepared transaction, bundle, mode, network, input OutPoint,
   CellOutput and data against live resolution. It requires the direct
   Type group and checks the successor and any predecessor against its
   Script. The application supplies an exact, version-checking decoder
   for Cell data. Its algorithm numbers, key identities, verifier hashes,
   seal encodings and message contract must agree with the approved deployment.
2. Inspect the returned `Plan`. Each policy has one member per algorithm
   in strictly increasing order. All current members approve, followed by
   the new members in successor order. A retained key signs once. The
   application can authorize a specific single-algorithm replacement by
   pinning `Rotation { from, to }` independently of the transaction.
   A hybrid cannot drop an algorithm. A changed verifier or encoding for
   a retained algorithm requires another policy contract.
3. The second witness is a dedicated, canonical WitnessArgs. Its lock
   field contains consecutive zeros. Supply one nonzero placeholder width
   per approval in `Transition::placeholders`. Each writer owns its entire
   encoded response. The wallet must use the final length and payload
   of the extra after all approvals.
   Other fields must be absent. The plan binds signer requests to the
   network, deployed identity, interface, old Cell, old and new policies,
   rotation rule, raw transaction and ordered transcript. The binding is
   coordination data. The Type must independently enforce spending rules.
4. Add the ordinary Lock writer and construct a `Session`. Check the full
   proposed operation and writer set in `Authority::authorize`, independently
   verify each seal with its selected algorithm in `verify`, and run every
   Script group on the final bytes in `verify_final`. Re-resolve liveness
   before submitting. A plan cannot establish a live Cell, signature,
   independent human control of two keys, or a chain commitment.

### Fixed and variable approvals

Each `Member` declares one `SealEncoding`. Use `Fixed { bytes }` for the
unchanged exact-width encoding. Use `U32Le { minimum, maximum }` for an
explicitly framed protocol. In the latter case the writer supplies the
little-endian u32 payload length followed by the proof. Bounds refer to
the payload and exclude the header. The complete seal is at most 65,536
bytes. Empty proofs, reversed bounds and oversized commitments reject.
Several members can vary independently, including an old and new key
during one rotation. Their boundaries follow approval order.

Call `member.encoding.encode(proof)` to prepare a response. In
`Authority::verify`, use `member.encoding.decode(&response.seal)` and
verify that exact proof under the bound algorithm. The generic session
enforces encoded size and writer positions. The application must check
the inner framing and signature. In `verify_final`, use
`plan.proofs(lock_payload)` to reconstruct every proof before independent
verification. Truncation and trailing bytes reject. A policy Type must
enforce its own encoding and ordered verifier calls on chain.

The coordination commitment `cellscript-cpc-rotation-v2` binds the entire
encoding of every incumbent and new key. Discard older signing requests
and resolve from the live Cell. The raw transaction message retains its
domain. Adding a length header to a deployed fixed-width contract requires
a new deployment and an authorized migration.

The session limit includes the additional Lock writer. Use
`cargo test --locked -p cellscript-ckb-adapter` for the policy and session
tests. These host tests do not establish acceptance by a deployed Type.

### Reviewing CPC transitions in a generated wallet

A TypeScript builder generated from ELF metadata for one action with no
Lock entries exports `reviewCpcTransition` when every signing operation
uses the literal CPC personalization. The review checks the complete
raw span, prefix width, empty suffix and framing on **every** path.
A matching domain alone cannot authorize a different message.

```ts
const deployment = {chainId, genesisHash, typeHash, rotation: {from: 0, to: 7}}
const pending = reviewCpcTransition(proposal, spent, deployment, decodePolicy,
                                    {kind: "reservations", widths})
const final = reviewCpcTransition(signed, spent, deployment, decodePolicy,
                                  {kind: "assembled"})
```

Pin the generated SDK, network, full Type Script hash, live input and
decoder independently of the proposal. Supply lower-case 32-byte hex
hashes with a `0x` prefix. Use `rotation: null` to forbid retiring an
algorithm. The input contains packed `out_point` and `output` bytes and
the raw Cell `data`. The deployment-specific decoder must check the
entire wire format and return a `bigint` revision and ordered members
with their algorithm, key, verifier hash and proof encoding. Authenticate
the initial policy and the permitted verifier interfaces separately.

Review `members` in approval order. Each `ranges` offset starts at the
second witness Lock payload. Reservation widths describe zero-filled
space. Assembled ranges use each fixed or length-prefixed proof. Each
stage returns the raw transaction hash, message descriptor, digest and
rotation context for comparison with the Rust adapter. The context
also commits to network, interface, predecessor and decoded policies.
Keep the reviewed context and compare it again after assembly. The
CPC digest excludes witnesses. Review the final standard wallet message
separately after filling all proofs.

This review accepts one input, one successor and two witnesses. It
uses the resolved Lock reader's transaction and Script limits. It
does not authenticate the decoder, verify signatures, admit a bundle,
execute Scripts or grant a writer permission to change the transaction.

### Collecting CPC proofs in a generated wallet

Use `prepareCpcSigning` for the unanimous transition above with one
independently authenticated standard secp256k1 sighash Lock. Pin the
complete Lock Script hash and check its deployed code and owner. Start
with a 65-byte zero Lock seal in the first WitnessArgs and one zero
reservation per policy approval in the second. The session has at most
31 policy writers and one wallet writer. The maximum framed result must
fit the resolved Lock reader's byte limit.

```ts
const layout = {walletLockHash, widths}
const responses: CpcSigningResponse[] = []
function resume() {
  return prepareCpcSigning(proposal, spent, deployment, decodePolicy,
                           layout, responses, verifyProof)
}
let stage = resume()
for (const request of stage.pending) {
  const proof = await authorizeAndSign(request)
  responses.push({writer: request.writer, request: request.id, proof})
}
stage = resume()
```

Only dispatch independently authorized requests. Each member signs the
CPC digest. Use the request's algorithm, key, verifier and declared proof
encoding. Return the raw proof as lowercase `0x` hex without its length
header. The SDK adds the u32 little-endian header where required.
The synchronous `verifyProof(request, bytes)` callback must authenticate
the exact signer and signature under the selected verifier contract.
It receives copies. Only the Boolean value `true` admits a response.

Keep the original proposal and the response array for resume. The array
is JSON serializable. Restore it only alongside independently checked
inputs and policy. Each call rebuilds the request IDs, rechecks every
submitted proof and returns the missing requests in approval order.

Every stage also exposes `steps` in writer order and `progress` for the
current response set. Each step lists its direct `predecessors`, earliest
`wave` and `input_bytes` interval before hashing. The wallet counts both
u64 length words and every framed proof. The policy counts its 32-byte
identity and the raw transaction. Admission reserves space for every
possible expansion before any shrinking approval arrives.

`progress.candidate` commits to the entire packed transaction with
verified proofs in their original writer order. Missing approvals retain
their initial zero reservations. `progress.writers` shows which writers
are ready, waiting or accepted. The assembled state still reports
`awaiting-final-verification`. The generated wallet can compare these
fields with the native schedule. The native session identifier depends
on the admitted preparation and is separate from wallet request IDs.

At every stage `placements` follows the native
[seal positions](#reviewing-a-signing-schedule), with the wallet last
even though its Lock comes first on the wire. A framed member's
`packed_offset` identifies the four-byte length word. Its raw proof
begins four bytes later. The seal hash covers both. The wallet's
reservation is always 65 bytes. A reservation review compares the two
original placeholder ranges even when all submitted proofs have already
changed the candidate lengths. Compare the candidate, writer states
and placements from the same review before displaying ranges to sign.

Use `previewCpcApproval(source)` for a separate comparison with a trusted
native preflight. This and reservation review take the same
`CpcSigningSource`, including the original unsigned proposal, deployment,
decoder, layout, responses and proof verifier. The preview rechecks
every received proof and returns the first pending policy `request`,
the current candidate commitment, the private `probe` commitment and
the probe's encoded `ranges` relative to the second Lock. These ranges
may move when a shorter reservation expands to a full framed proof.
The wallet gets no bytes to submit from this call.

Compare `candidate` to the native schedule before review. Compare `probe`
to the observed packed transaction hash and the rejecting child index
to `request.writer`. Keep subsequent proofs in the transaction even when
that child stops execution. The preview rejects a completed policy,
including one awaiting a wallet response. Only local execution can
establish the caller, the observed verifier prefix and the exits.

- `policy` exposes the missing independent member requests. Responses
  may arrive in either order, including for two different variable widths.
- `wallet` exposes the last writer after the SDK has framed every proof
  and recalculated the standard Lock digest over the actual extra witness.
  Append this 65-byte response last and resume again.
- `assembled` returns `packed` after checking the final Lock message.
  Check the live input again and verify every Script group on these
  exact bytes before submitting.

The coordination ID hashes the UTF-8 domain
`cellscript-cpc-wallet-request-v1`, a zero byte and a compact JSON array
with CKB BLAKE2b-256. In order the array contains the assurance mode,
CPC rotation context, packed proposal hash, ordered reservation widths,
wallet Lock hash, writer index, signing digest and message descriptor.
The wallet index follows the last policy member. A different mode,
proposal or reservation partition requires a new request. Replacing
a variable proof invalidates the wallet request when its digest changes.
Sign the specified digest only. The ID coordinates responses and confers
no authority. A verifier failure, duplicate writer or stale response throws
without publishing a partially written transaction.

### Resizing CPC approval reservations

A wallet can change the widths of the zero reservations in the second
witness. The SDK constructs the replacement from the original unsigned
proposal. It keeps the raw transaction and first witness byte for byte.
The spent Cell, deployment, decoder, verifier and assurance mode remain
the same. Use the same independently authenticated inputs and repeatable
callbacks as for initial signing.

```ts
const source = {packed: proposal, spent, deployment, decode: decodePolicy,
                layout, responses, verify: verifyProof}
const widths = [108, 96, 108, 96]
const review = previewCpcResize(source, widths)
const change = resizeCpcSigning(source, widths, review, checked => {
  return authorizeTransfers(checked) // Explicit selection of eligible writer indices
})
```

In a four-member rotation starting at widths `[108, 96, 108, 1]`, the
last reservation changes. If all members already responded, only writers
0 through 2 are eligible. Moving a reservation invalidates its response
even if its width stays the same. Repartitioning equal total space can
change request IDs without changing the packed unsigned bytes. The final
Lock always waits for fresh member approval after a resize.

The JSON review includes each member's identity, old and new coordinates,
encoded proof commitment and eligibility. It binds the two unsigned
proposals, the previous candidate and the candidate with every eligible
response retained. Commitments cover complete packed bytes with CKB
BLAKE2b-256. Each encoded proof includes its length word when required.
A preview verifies every submitted proof, including any old wallet seal.
Applying it recomputes the review before calling the authorizer. An empty
selection imports nothing. Duplicate, ineligible or stale selections fail
as a unit. Each approved transfer receives the new request ID and must
pass the verifier again.

Save `change.packed` as the new **unsigned** proposal with `change.layout`
and `change.responses`. The selected partial candidate appears only as
`change.importedCandidate`, a hash. Continue from `change.state.pending`
and use the new inputs with `prepareCpcSigning`. Only the assembled state
returns signed bytes. Separate Script execution and live Cell checks
remain required.

### Reviewing CPC execution before dispatch

The [execution review](../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/cpc/execution.rs)
supports one CPC Type, its ordered child verifiers and a standard
secp256k1 wallet on the single input. Use `cpc::secp_wallet_plan(unsigned, lock_hash)`
for the last writer and supply the spent Cell to `Session::with_inputs`.
The wallet owns the full 65-byte lock in slot zero.
Its policy identity is the complete input Lock hash. The transcript binds
the raw transaction hash and the length and bytes of the zeroed head.
The logical read of slot one includes its final u64 little-endian length.
The application must pin the Lock program and authenticate the wallet.

Call `transition.review_execution(&session, stage, decode, select, observe)`.
Use the same trusted state decoder as for `resolve`. Review runs before
each signer call and again on the fully signed candidate. Each call
resolves the plan anew and rechecks the session, accepted signatures,
writer positions and request identity. A failed review leaves the session
unchanged. Stop dispatch on any error.

| ReviewStage | Execution required |
|---|---|
| `Approval { request, rejection }` | Target the first missing approval in verifier order. Keep every accepted seal, including later replies, in a private copy. Fill each outstanding proof with zeros at its maximum width and encode its length header where applicable. Supply `ProofRejection { verifier, policy }` with the independently pinned nonzero exits. Earlier children must succeed. The pending child must exit with `verifier` and the Type with `policy`. No later child may run. |
| `SecpWallet(request)` | Require every approval and match its encoded bytes to the actual candidate. Independently reconstruct the standard wallet digest from the resolved input and current witnesses. The complete Type must accept before wallet dispatch. |
| `Signed` | Require every response, including the wallet. Repeat the wallet check, execute the Type on these exact signed bytes and require success before calling `finish`. Accepted responses may have been restored in any dependency-valid order. |

The trusted selector receives the exact transaction that will run, including
the probe's framed placeholders. Return `PolicySite { program, loaded, index }`
using the independently admitted program, authenticated executable bytes
and the index the policy should call. Derive the index before execution
from the deployment policy and the current bytes. A selector for a
single-site Type can use index zero. A policy that inspects proof bytes
must select again after a response, restoration or extension. Two callers
can produce the same digest, so a digest match cannot select the caller.

The trusted observer receives that transaction, Type Script and a
`VerifierTrace`. Run the selected group with the authentic dependencies.
Feed `trace.step(pc, registers, read)` every parent VM instruction before
execution, following the [observation contract](#checking-which-signing-operations-ran).
Feed each successful load to `trace.child(vm, loaded, argv)` and each
normal exit to `trace.child_exit(vm, status)`. The CPC Type computes
one shared digest before the first child. Each invocation uses a fresh
nonzero VM ID and must finish before the next. For wallet and signed
reviews every child must exit with zero.

This execution review accepts the hex4 ABI only. In order, the four
lowercase hexadecimal arguments encode the one-byte algorithm, unframed
proof, 32-byte digest and 20-byte key. The policy stores the key with
twelve trailing zero bytes. Review rejects an unrepresentable member
even when the probe would stop earlier. Obtain the child program bytes
and raw arguments from the loader. A missing exit, an interrupted VM or
a report reconstructed from the parent exit cannot complete a review.

Drop every trace clone before returning the `TypeExecution` report. The SDK
finishes the capture against the first policy writer's actual request,
including at the wallet and signed stages. It returns the single checked
`Invocation` after rechecking the policy and ready requests. Missing
steps at the selected call, an unreturned helper, an extra call or a
different caller invalidate the review.

Report the full packed transaction hash, Type Script hash, executable data hash,
one executed packed hash operation with its original arguments and result,
every verifier invocation in execution order and the Type exit. For each
call report the actual program data hash, algorithm, key identity, digest,
proof length and CKB hash of the proof payload without its length header.
Record all calls, including the one whose proof failed. Reject missing or
ambiguous observations at their source. Never copy an expected value into
an unobserved field.

The SDK compares that observation with its independently resolved inputs.
A caller-supplied report has no standalone evidentiary value. A probe can
only test the branch taken by its own bytes. A program can switch branches
on a real seal. Do not submit probe transactions. Keep signature verification,
the final check of all Script groups and live chain validation in place.
