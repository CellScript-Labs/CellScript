# Checking a fixed assignment of transaction roles

Run this analysis when several independent validators rely on the same
Cells. Supply requirements from the application and an independently
reviewed deployment policy. Reading expected handles from an untrusted
candidate would let the candidate choose its own policy.

```sh
cellc protocol bundle check manifest.json --role-rules rules.json --output analysis.json --json
```

The CLI requires direct independent artifact admission. A compiled-only
bundle or an open participant requires its own admission path. The Rust
entry points are `ProtocolBundleVerifier::analyze_roles` and
`analyze_roles_file`. Both reconstruct the bundle from the original files.
Neither accepts a previous JSON report as proof.

The command checks a bounded assignment. It does not search for another
assignment or decide arbitrary program equivalence. The example shares
output zero between two readers. Each reader can use a different byte
layout. Only the bytes each reader actually requires must agree.

```json
[
  {
    "name": "same-record",
    "role": {"artifact": "reader", "claim": "observed"},
    "requirement": {"kind": "alias", "other": {"artifact": "writer", "claim": "published"}}
  },
  {
    "name": "check-tag",
    "role": {"artifact": "reader", "claim": "observed"},
    "requirement": {"kind": "data", "offset": 0, "bytes": "0x01", "exact_size": 8}
  }
]
```

## What the checker decides

Each rule names an existing artifact and a claim. Witness rules use
the witness claim namespace. Other rules use Cell claims. Rule names must be unique.
The bundle limits apply, including 64 artifacts and 4,096 role bindings.
A rule file may contain up to 4,096 rules within the 8 MiB file limit.
The materialized source and absolute index identify each Cell. Input and
output zero are different slots. Two inputs spending one OutPoint conflict.

| Requirement | Decision |
| --- | --- |
| `alias`, `separate` | Compare the two source and index pairs using `other`. |
| `position` | Match `location` and `index` exactly. |
| `capacity` | Allocate a positive output interval from `start` through `start + amount`, excluding the end, in shannons. Reject overflow, excess and overlap across all roles at that output. |
| `data` | Compare exact bytes at a byte offset. Omit `exact_size` to leave the total length open. Missing data remains unknown. |
| `witness-read` | Require a shared reader at an absolute slot and field, then check presence or a byte range. |
| `produced` | Bind a closed typed result as specified below. |
| `derived-type-id` | Check an output identifier derived from the actual first input and the absolute output position. |
| `opaque` | Record an unresolved application predicate. |

An allocation represents an application requirement on physical capacity.
It grants no token credit, authority to sign or proof of payment.
Recipe unit partitions retain their existing separate rules. Explicit
application predicates add no new effects to a validator.

## Independent readers of one witness

Two applications can require overlapping ranges from a single physical
slot. Each rule pins an existing `shared-read` claim by name, index and
field. For example, one reader checks a four-byte header and total size.
Another reads a version byte inside that header and a four-byte counter.

```json
[
  {
    "name": "header",
    "role": {"artifact": "publisher", "claim": "tag"},
    "requirement": {
      "kind": "witness-read", "index": 1, "field": "raw",
      "expect": {"kind": "bytes", "offset": 0, "bytes": "0x4e545331", "exact_size": 8}
    }
  },
  {
    "name": "counter",
    "role": {"artifact": "reader", "claim": "sequence"},
    "requirement": {
      "kind": "witness-read", "index": 1, "field": "raw",
      "expect": {"kind": "bytes", "offset": 3, "bytes": "0x3101000000"}
    }
  }
]
```

For `raw`, offsets start at byte zero of the slot. For `lock`, `input_type`
and `output_type`, they start at byte zero of the field payload. Lengths
exclude the outer framing. A zero-length read requires a present field
and an offset at or before its end. Use `"exact_size": 0` for present
empty and `"expect": {"kind": "absent"}` for an absent optional field.
A commitment establishes presence. Without the payload, a byte predicate
remains unknown. If two byte requirements specify different values
for the same position or inconsistent lengths, their combination still
conflicts. A missing slot conflicts even for an absence check.

These are application checks over the concrete transaction. They establish
no guest control flow, common interpretation, signer coverage or authority
to change bytes. The physical ABI, commitment, signing domain, whole-slot
writer, closed roles and all independent artifact checks remain in force.
Any failed read blocks a required assignment and suppresses derived results.

## Produced data

A `produced` rule identifies the reader's shared claim. Its requirement
takes `closed_role`, `producer_handle_hash`, `reader_handle_hash`, absolute
output `index` and the entire expected `data` as lowercase prefixed hex.
The two handle values are the 32-byte unprefixed hashes of the admitted
exact handles. They commit to the selected entries, interfaces, artifacts,
deployment network, complete Script identities including arguments, and
code dependencies. Pin each to the intended operation and domain. The same
artifact deployed with different arguments needs a separate pin.

This fragment admits a single-entry Type producer using an immutable
direct code dependency. Its group has exactly one output and no inputs.
A single create must match the shared schema and the aligned output data
position. The independent reader needs a static full-width read of that
output starting at offset zero. Process calls and unsupported selectors
remain unresolved. A static access identifies a possible read. Actual
control flow and successful validation require independent group execution.
The application must bind the operation in its Scripts as well.

The rule verifies the declared result against concrete transaction bytes.
Both participants need a named claim for their actual deployment CellDep.
For each successful rule, `produced[rule_name]` records the closed role,
schema, absolute output index, byte length and prefixed CKB BLAKE2b-256
hash of the complete output payload. Each participant includes its original
role reference, exact handle hash, complete Script hash, absolute CellDep
index and zero-based `access_index` into the selected entry's
`ckb_runtime_accesses`. For the producer this identifies the aligned
create. For the reader it identifies the first matching static
`LOAD_CELL_DATA` site. A site ordinal is local to that admitted artifact.
It does not indicate which branch ran.

The producer's reviewed behavior, external code semantics and the live
contents of a CellDep require separate evidence. A closed binding alone
cannot establish a result from an opaque binary. An application that needs
a guaranteed result must require the rule and successful execution of all
participating groups on the same transaction.

## Derived output identifiers

Use `derived-type-id` for a narrowly defined creation result from an
independently reviewed external Type. It establishes a byte relation that
can be checked even when the producer has no CellScript artifact.

1. Pin the exact `producer` deployment, including the network, immutable
   code hash, direct code CellDep and complete Script with arguments.
   Supply the independently admitted reader's `reader_handle_hash`.
2. The rule's shared read claim selects output `index` with that exact
   Type. The reader owns output `reader_index` and expects its own Type
   there. Each Type must have one output, no inputs and a distinct code
   dependency. The reader's arguments must equal the producer's complete
   32-byte Script hash.
3. The checker hashes the packed first CellInput followed by the absolute
   output index encoded as little-endian u64. All 20 or 32 producer
   argument bytes must match the corresponding prefix of that CKB digest.
   Missing OutPoint or since values leave the result unknown.
4. The independently admitted reader must have static accesses to the Type
   hash at the producer output and the 32-byte Type arguments at its own
   output. A read site does not prove a comparison executed. Review the
   reader's operation and verify both groups on the same final transaction.

The report records each successful observation under `derived_type_ids`
by rule name. Any conflict or an unresolved check other than RC302 clears
both `produced` and `derived_type_ids`. An external Lock or Type retains RC302 even when the
identifier is known. Resolving the identifier grants no typed data claim,
payment credit, authorization, evidence of live code or guarantee about
external program behavior.

## Mandatory Recipe results

Pass a nonempty map of named
[`RecipeResultRequirement`](../src/protocol_bundle/recipe/results.rs)
values to `RecipePlan::check_results` with the verifier, original bundle
input and base directory. Choose the expected handles, deployments and
data independently of the submitted transaction. Every requirement names
one reader Action, its physical claim and its exact handle hash.

| Contract | Recipe binding | Required observation |
| --- | --- | --- |
| `Produced` | Named typed result and a declared consumer | Pinned producer, full expected output bytes and the selected reader's full-width read site |
| `DerivedTypeId` | Named producer output and reader Type output | The independently derived identifier, complete pinned deployment and the reader's Type hash and argument read sites |

The method derives absolute coordinates from the plan, checks all
requirements in one admission and rechecks every declared typed binding.
Ask for each reader whose read is mandatory. Another reader sharing the
schema cannot supply its read site. A conflict or unresolved requirement
fails the call. The returned `rules_hash` commits to the projected role
rules. A successful call leaves opaque groups visible as RC302 and the
overall verdict remains `unknown` in their presence. Use
`require_compatible` when the whole assignment must be established.

The [mixed fixture](../tests/cli/recipe_results.rs) places a native
record, an external creation and its reader at outputs zero, one and two.
Its checks concern the record bytes and the external identifier. Data
inside the external output has no claimed interpretation. Actual group
execution and the live code dependencies require separate evidence.

## Diagnostics and evidence

The `cellscript-role-analysis-v3` report includes the checked bundle,
a commitment to the named rules, a verdict, conflicts and unknowns.
The ordinary bundle retains claims, entry and source-map hashes, ProofPlan
validation and checker reports. Each diagnostic points to a physical key or
an artifact. Overlapping credits identify both intervals. Admission errors
such as a forged sidecar fail before any verdict.

| Codes | Meaning |
| --- | --- |
| PB series | Existing ProtocolBundle identity, ownership, ABI or builder conflicts |
| RC201–RC207 | Group attribution, role relation, position, credit, data, overlap or dependency conflict |
| RC208–RC211 | Result identity, producer group, stale output bytes or a repeated input |
| RC212–RC214 | Wrong witness reader or coordinate, unexpected presence, incompatible length or bytes |
| RC301–RC306 | Unsupported effects or selectors, opaque group, absent data, opaque predicate, unresolved result or absent input identity |
| RC307 | A witness byte predicate needs the payload behind a commitment |

A conflict wins even when there are unknowns. The CLI exits successfully
only for `compatible`. Use `Analysis::require_compatible` for the same
condition in Rust. A valid transaction with an external Lock can execute
while its advisory report remains `unknown`. Preserve its exact bytes and
review the external evidence separately. This command never signs, submits,
or claims that the transaction will execute.

The [Unique Cell deployment](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/d38eef1dda586a2607c33a6d4a10f1f75adbe318/research/derived-id)
exercises a derived producer identity with the original Type and an
independent reader. The creation committed at 1,747,849 cycles. Five
node controls and eight host checks rejected. A separate simulation
accepted changed data under the same derived identity. The identity
alone cannot authenticate arbitrary payload bytes. The overall verdict
remains unknown (RC302) for the external programs.

The [shared witness experiment](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/77a71d664678ac28beafe2f8e500619dce6f58bc/research/shared-witness)
checks a closed producer result and overlapping reads in one transaction.
Two isolated deployments committed the notice. Each rejected eight signed
controls and nine contradictory host requirements. The wallet remained
outside static artifact admission.

The [wallet replay](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/56e43b40839a32c0ec61921a79296928275b9ec7/research/role-wallet)
repeated both experiments twice with CellScript 34bb03f4a. The generated
SDKs resolved the funding Lock and reproduced the signature digests for
32 cases. The 26 signed refusals passed wallet verification and failed
at a Type group. Editing just the notice header, sequence or extra length
kept the raw transaction hash and changed the wallet digest. In each
deployment the role report retained RC302 for the external wallet.

The [v3 signed reader comparison](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/ad1898f78096251aed80eb654de3de206da09dab/research/role-reads-v17)
used compiler `1cc0aca7` and two disposable CKB nodes. The native reader
copied the eight available Notice bytes and used 8,829 cycles. The
external identifier reader loaded its own arguments with the complete
producer Script hash and used 7,951 cycles. Both stepped runs matched
the ordinary verifier's exit and reader cycles. The two paths also
covered 13 signed refusals and 17 contradictory role requirements.
Both reports retained RC302 for the wallet. The external Type
contributed a second RC302. Offline reconstruction reproduced the
two reader ELFs and both sets of observed bytes. The temporary source
paths changed the metadata and bundle commitments.

See the [Recipe design](CELLSCRIPT_RECIPE_DESIGN.md) and
[ProtocolBundle tutorial](wiki/Tutorial-17-ProtocolBundle-End-to-End.md).
