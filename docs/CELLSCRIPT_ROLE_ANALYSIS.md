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

A rule names an existing artifact and Cell claim. Rule names must be unique.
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
| `produced` | Bind a closed typed result as specified below. |
| `opaque` | Record an unresolved application predicate. |

An allocation represents an application requirement on physical capacity.
It grants no token credit, authority to sign or proof of payment.
Recipe unit partitions retain their existing separate rules. Explicit
application predicates add no new effects to a validator.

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
The producer's reviewed behavior, external code semantics and the live
contents of a CellDep require separate evidence. A closed binding alone
cannot establish a result from an opaque binary. An application that needs
a guaranteed result must require the rule and successful execution of all
participating groups on the same transaction.

## Diagnostics and evidence

The `cellscript-role-analysis-v1` report includes the checked bundle,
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
| RC301–RC306 | Unsupported effects or selectors, opaque group, absent data, opaque predicate, unresolved result or absent input identity |

A conflict wins even when there are unknowns. The CLI exits successfully
only for `compatible`. Use `Analysis::require_compatible` for the same
condition in Rust. A valid transaction with an external Lock can execute
while its advisory report remains `unknown`. Preserve its exact bytes and
review the external evidence separately. This command never signs, submits,
or claims that the transaction will execute.

See the [Recipe design](CELLSCRIPT_RECIPE_DESIGN.md) and
[ProtocolBundle tutorial](wiki/Tutorial-17-ProtocolBundle-End-to-End.md).
