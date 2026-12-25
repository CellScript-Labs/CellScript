# CellScript ProtocolBundle v1

The [Recipe design](CELLSCRIPT_RECIPE_DESIGN.md) describes authoring and
planning nested business Actions for this transaction boundary.

Status: 0.30 development contract for issues
[#9](https://github.com/CellScript-Labs/CellScript/issues/9) and
[#10](https://github.com/CellScript-Labs/CellScript/issues/10), plus the exact
artifact identity layer of
[#11](https://github.com/CellScript-Labs/CellScript/issues/11).

## Boundary

`cellscript-protocol-bundle-v1` is an off-chain composition object for one or
more CKB Script artifacts. The source-admitted Developer path supports
direct Lock and Type groups. The independent offline checker:

1. loads each referenced ELF, compile metadata, lowering record, source map,
   and action-builder manifest from paths confined to the input document's
   directory;
2. admits every artifact through `cellscript-artifact-checker` and the current
   metadata validator;
3. binds the selected entry, package/lock identity, exact ELF hash, interface,
   typed semantics, target profile, deployment, code CellDep, and generated
   builder projection, then derives an exact Script/verifier receipt and
   fixed-width handle;
4. merges explicitly named input, output, witness, CellDep, HeaderDep, fee,
   and change claims against one deterministic transaction skeleton;
5. validates that same skeleton and its explicit builder-assumption evidence
   against every admitted artifact's compile metadata; and
6. resolves closed cross-Script roles through checked Molecule schema,
   interface, ELF, and deployment identities; and
7. emits a stable bundle hash, conflict report, and runtime evidence template.

A native application that checks multiple direct bundles can keep a
`ProtocolBundleVerifier` for the run. It retains up to 64 successful
standalone checker reports under the default checker policy, keyed by the
hashes of the ELF, metadata, lowering record and source map. Each group
resolves and reads its confined files before reuse. Each group still
receives its own admission receipt and goes through metadata validation,
entry and deployment binding, builder validation, role checks and
transaction checks. One-shot CLI checks use a fresh independent check.

This layer does not link ELF files, merge their trust boundaries, call one CKB
Script from another, query RPC, sign, submit, or claim CKB-VM/chain evidence.
The separate `cellscript-ckb-adapter` materialization boundary can turn a
successful report with concrete fields into one packed CKB transaction without
changing those limits.

## Developer admission from locked source

The finance SDK selects compiled admission by default. The corresponding
CLI command is `cellc protocol bundle check --artifact-assurance compiled
<input>`. A compiled input supplies a `compiled_source` recipe with a
local package path and locked environment for each artifact, plus the
artifact, metadata and generated builder manifest when applicable. The
checker reproduces the frozen build and verifies the exact bytes,
selected entry, package, lock, network and deployment identities. This
path accepts direct CKB data-hash Lock and Type groups and reports source
admission without independent receipts or sidecars. Rust materialization
requires the admission digest from the trusted local report.

Use `cellc protocol bundle replay first.json second.json --json` to replay
several source-admitted transactions from the same frozen run directory.
The command returns the existing compiled report for each manifest in
argument order. It accepts up to 64 manifests and retains up to 64 local
builds for that invocation. Groups selecting the same canonical package,
environment and entry can share its compiled output. Each reuse recaptures
the lock, package owners and complete source closure. Each group checks
its own ELF, metadata, entry, deployment and builder files before
transaction validation. The replay performs no lock writes or network
resolution. A single `check --artifact-assurance compiled` invocation
also shares the compiled output across groups in its manifest.

Explicit `--artifact-assurance independent` selects the independent
route described by the input contract below. Exact and open handles,
closed roles and Type-hash deployment-line admission use that route.
Both routes validate transaction roles, witness claims and dependencies.
[Finance SDK runs](../examples/ckb-sdk-builder/README.md#disposable-financial-node-example)

### One status entry for Lock and Type groups

Use `lock-and-type` when a deployed program applies the same transaction
checks in either role. Select the artifact by name in the locked package.

```toml
[[artifacts]]
name = "payment"
context = { kind = "lock-and-type" }
bindings = "transaction-absolute"
coverage = "action-defined"
dispatch = "single-entry"
entry = "verify"
```

The selected entry must be a parameterless action with an explicit `u64`
status result. It has no entry payload, bound Cells, lifecycle operations or
process calls. Group-relative reads are rejected, including reads in helpers.
The checker validates this boundary against the typed entry and inferred
effects. A small example of the status convention follows. It checks only
input count and cannot authenticate a payment.

```cell
module shared_status;
public action verify() -> u64 {
    if ckb::cell_count(source::input(0)) != 1 { return 23; }
    return 0;
}
```

The existing VM exit convention applies. Use zero for success and explicit
nonzero failure codes representable in the target exit byte. The author
must enforce authorization and state invariants in the action. Declaring
the two roles proves neither property.

Both routes bind `entry.kind = "action"` and the exact action name. For
compiled admission, set `compiled_source.artifact = "payment"`. The typed
entry records `script_role = "lock-and-type"` and
`trigger = "lock-or-type-group"`. This changes the entry contract identity
even if the ELF matches an ordinary Type build. Check the generated builder
and the intended deployment against that contract.

Each transaction descriptor and Recipe port still specifies one concrete
`script_role`. Use `lock` for spent inputs or `type` for typed inputs and
outputs. An output Lock is dormant. CKB tracks the two groups separately
even when their Script hashes match. Account for both executions if both
groups are active. A single admission supplies evidence for its own role
only. Ordinary Type actions remain ineligible for Lock admission.

### Tagged Type groups

For a `policy-witness-v1` Type artifact, the bundle entry names the action
selected by this transaction. The Developer recipe names the artifact in
`compiled_source.artifact`, so replay can reproduce its dispatcher from the
locked package. The generated builder manifest binds the same declaration.

Admission finds the group by the complete deployed Type Script. It reads the
concrete `WitnessArgs.input_type` at the first group input's transaction
index, or the first group output's index for an output-only group. It checks
the serialized witness bound, the canonical envelope, the Type role, the
complete Script hash and the tag for the claimed action. Fixed groups also
check the selected action's input and output counts. The artifact's positional
decoder and business predicates run on CKB during transaction execution.

## Schemas and hash

The local authoring document uses
`cellscript-protocol-bundle-input-v1`. Its artifact paths are local evidence
locators and are excluded from the resolved bundle hash. Successful checking
emits a `cellscript-protocol-bundle-v1` object inside a
`cellscript-protocol-bundle-report-v1` report.

The `bundle_hash` is CKB Blake2b-256 over:

```text
"cellscript-protocol-bundle-v1" || 0x00 || canonical_json(resolved_bundle)
```

Artifacts are sorted by ID. Role, witness, dependency, and policy claims are
sorted by their physical key and artifact identity. Transaction arrays keep
their exact order because their position is part of CKB semantics. Reordering
input declarations that describe the same composition therefore retains the
same hash, while changing an index, claim, deployment, checked artifact, or
transaction slot changes it.

## Input contract

The top-level input contains:

| Field | Contract |
|---|---|
| `network` | Non-empty chain ID plus canonical `0x`-prefixed 32-byte lowercase genesis hash |
| `artifacts` | 1 to 64 independently checked ELF references |
| `deployment_lines` | Required exact active Type ID admission/code Cell evidence for every `ckb-type-hash` artifact; forbidden for other profiles |
| `transaction` | Version-0 transaction skeleton with exact ordered cell, witness, CellDep, HeaderDep, fee-policy, and change-policy commitments; optional concrete adapter fields and bounded-output-plan evidence are hash-bound when present |
| `roles` | Named input/output indexes with exclusive or shared-read ownership and optional exact Script/resource/cell/capacity requirements |
| `closed_roles` | Typed provider/consumer relations over existing Cell or witness claims, using `cellscript-protocol-closed-role-v1` |
| `witnesses` | Exact `WitnessArgs` field or frozen raw slot, ABI, commitment, signing domain, and write/read ownership |
| `cell_deps` / `header_deps` | Named logical dependencies mapped to exact global positions |
| `policies` | Fee or change policy hashes with exclusive or shared ownership |

Every artifact record names a package coordinate and exact `Cell.lock` node
identity, one selected action/lock/function, the Script role (`lock`, `type`,
or `spawned-verifier`), four checked artifact files, and one exact deployment.
Action entries must also supply the `cellscript-generated-action-builder-v1`
manifest emitted by `cellc gen-builder`. Its metadata/artifact/compiler/profile
identities, runtime contract, structural manifests, and selected action
projection must agree with the admitted metadata. Lock entries may omit it
because the current generated builder surface is action-oriented.
For `data`, `data1`, and `data2` deployments, the Script code hash must equal
the checked ELF's CKB hash. A `type` deployment binds the separately supplied
Type-hash identity. All deployments must use a hash type admitted by the
artifact target profile.

Every resolved artifact contains two additional issue #11 identities:

- `exact_handle_receipt` uses
  `cellscript-exact-script-handle-receipt-v3` to bind package coordinate,
  exact `Cell.lock` node, selected entry, Script role, interface, typed
  semantics, ELF, target profile, the package/Registry ABI hash, verified
  bundle, deployment Script, code CellDep, and chain identity;
- `exact_handle` uses `cellscript-exact-script-handle-value-v1` and
  `CSHDLv1-fixed-202`, a 202-byte value containing a magic/version class,
  explicit Script role, and six 32-byte commitments for the receipt, complete
  CKB Script, interface, ELF, target profile, and runtime ABI.

The complete Script commitment is CKB Blake2b-256 over canonical Molecule
`Script` bytes. Its encoding is checked against `ckb-types` for `data`,
`data1`, `data2`, and `type`. Data-hash deployments require the Script
`code_hash` to equal the admitted ELF hash; Type-hash deployments retain an
explicit exact-code-Cell policy and bind the ELF and code CellDep separately.
The handle is a copyable identity value. It does not own, create, consume,
replace, relock, execute, or authorize a Cell.

Every `ckb-type-hash` artifact additionally requires one
`cellscript-deployment-line-admission-evidence-v1` record. It retains the full
line receipt and `CSLINv1-fixed-386` value, a distinct standard TYPE_ID
admission Cell and TYPE_ID code Cell, the admission Cell's exact
`CSREGv1 || line_handle_hash` data, both data hashes, and the two direct CellDep
positions. The checker binds the current exact receipt to the independently
admitted artifact and rejects yanked state or any Script, data, out-point, or
position substitution. The runtime adapter remains responsible for obtaining
these Cell records from the selected chain and proving both out points are live
immediately before signing. It now does so in the dependency-resolution stage:
the node query set is the union of artifact code CellDeps and deployment-line
admission/code CellDeps, and the ready-to-sign evidence records the number of
verified deployment-line Cells. The adapter also retains the resolved target
profile name and independently rejects a missing line or a `data2`/`type`
profile substitution.

Paths must be relative, must resolve to regular files inside the input
document's directory, and are read only after byte budgets are checked. The
standalone checker must report verified binding, structure, lowering, and
typed semantics for every artifact.

## Ownership

`exclusive` means one artifact owns the cell role. `shared-read` means the
artifact only observes it. Two exclusive claims on one physical cell conflict.
One exclusive role and compatible shared readers can coexist, which permits a
Lock Script and Type Script to validate the same Cell. Explicit expected Lock,
Type, resource, cell, and capacity values must still agree with each other and
the transaction skeleton.

Witness fields use `exclusive-write` or `shared-read`. Multiple writers
conflict. A writer and readers may share a field only when their ABI, value
commitment, and signing domain agree. Optional `lock_bytes`,
`input_type_bytes`, and `output_type_bytes` values are exact lowercase hex. If
the corresponding commitment is present, it must equal CKB Blake2b-256 of
those bytes. This records ownership and materialization; it does not
manufacture a signature or canonical signing message.

### Frozen whole witnesses

Select the encoding at each absolute transaction index. A table object
describes `WitnessArgs`. An object whose only key is `raw` freezes a complete
payload, including an explicitly empty payload. For example, this slot
preserves zero bytes under an illustrative schema identity.

```json
{
  "raw": {
    "schema_hash": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bytes": "0x",
    "commitment": "0x44f4c69744d5f8c55d642062949dcae49bc4e7ef43d388c5a12f42b5633d163e"
  }
}
```

For slot 1 owned by the artifact `app`, include the following claim in the
top-level `witnesses` array.

```json
{
  "artifact": "app",
  "name": "extra",
  "index": 1,
  "field": "raw",
  "ownership": "exclusive-write",
  "abi": "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "value_commitment": "0x44f4c69744d5f8c55d642062949dcae49bc4e7ef43d388c5a12f42b5633d163e",
  "signing_domain": "sighash-all"
}
```

Use the digest of the agreed ordered schema in both `schema_hash` and `abi`.
The protocol defines that schema and its digest procedure. A tag alone can
refer to several incompatible layouts. Both digests in the slot are 32 bytes
in lowercase hex prefixed with `0x`. Compute `commitment` as CKB Blake2b-256
of the exact payload before the outer Molecule Bytes framing. Every raw slot
requires exactly one writer. Optional shared readers must agree on both
digests and the nonblank signing domain. Ownership authorizes construction
only. The adapter packs the committed bytes once, rejects any change during
SDK signing and records the frozen indexes. A missing slot, `"0x"`, an
encoded empty table and a present zero-length field remain distinct.

The compiler and adapter validate identity and byte consistency. Protocol
code still has to validate the layout, signing preimage and authorization.
A raw slot can never supply a selected handle, policy dispatch or bounded
output Plan field, even if its bytes decode as a table. The byte checker
compares raw content directly. It exposes field access only on table slots.
Resolve any mutable raw signature regions before freezing the payload.
When signing order requires changing frozen bytes, stop and rebuild the
bundle with new evidence. No arbitrary byte range can be unlocked here.

### Bounded output plans

An action that uses the admitted bounded output Plan contract adds one
`cellscript-bounded-output-plan-evidence-v1` record to the transaction
skeleton. The record binds the action and parameter, `WitnessArgs.input_type`
index, exact inner Plan bytes, current Type Script hash, and the strictly
ordered GroupOutput indexes. ProtocolBundle projects the committed witness
bytes plus each Cell's Script hashes and capacity into the per-artifact
metadata validator. This lets `PB212` validate the same Plan-to-output
correspondence before materialization while retaining the canonical skeleton
as the bundle hash input.

## Closed typed roles

A closed role connects already admitted artifacts; it does not select a Script
at runtime. The provider and every consumer reference an existing physical
Cell or witness claim:

```json
{
  "schema": "cellscript-protocol-closed-role-v1",
  "role_id": "settlement-record",
  "kind": "cell",
  "schema_identity": {
    "type_name": "SettlementRecord",
    "schema_hash": "...64 lowercase hex digits..."
  },
  "provider": { "artifact": "order-type", "claim": "settlement-output" },
  "consumers": [
    { "artifact": "token-type", "claim": "settlement-output" }
  ],
  "correspondence": "exact-physical-binding"
}
```

The provider must own the physical Cell claim with `exclusive`, or the witness
claim with `exclusive-write`. Consumers must use `shared-read`. Every claim
must resolve to the identical Cell slot, raw slot or `WitnessArgs` field and name the
same resource/ABI as `schema_identity.type_name`. Checked metadata for every
participant must expose that exact Molecule type name and schema hash.

The resolved record copies each participant's package coordinate, selected
entry, Script role, interface hash, ELF hash, complete deployment identity,
and exact fixed-width handle into the canonical bundle. This makes the relation
auditable and hash-bound; it does not mean that CKB-VM links the ELFs or calls
one Script from another.
Runtime-selected/open roles remain outside this schema and are tracked as
post-v1 work in [#29](https://github.com/CellScript-Labs/CellScript/issues/29),
dependent on [#28](https://github.com/CellScript-Labs/CellScript/issues/28)'s
separately versioned compatible-open Script-handle contract.

## Combining CKB deployment profiles

Architect bundles may contain both Data2 and Type-hash deployments. The
checker separately binds each artifact to its full target profile and script
hash type. Each Type-hash artifact still needs its own verified deployment
line. Developer compiled-source admission remains Data2 only.

Within a profile, the complete profile hashes must match. Across profiles,
the checker reconstructs both canonical ELF profiles and checks each original
digest. Only the profile name and permitted deployment hash types are omitted
from the subsequent comparison. VM version, ISA, syscall set, encoding,
witness and other ABI fields must agree. Recipe role, witness, network and
dependency checks continue to apply to the shared transaction.

## Conflict codes

The checker returns conflicts in stable code/key/artifact order and never
chooses a winner:

| Code | Class | Rejection condition |
|---|---|---|
| `PB200` | input ownership | Multiple artifacts claim exclusive ownership of one cell slot |
| `PB201` | output placement | A cell commitment or output placement disagrees |
| `PB202` | witness ABI | Witness field writers, ABIs, or commitments disagree |
| `PB203` | dependency ordering | A CellDep/HeaderDep identity or logical position disagrees |
| `PB204` | Script identity | Expected Lock/Type Script identity disagrees |
| `PB205` | resource identity | Explicit logical/Type-ID resource identities disagree |
| `PB206` | capacity | Exact or minimum capacity is not satisfied |
| `PB207` | fee/change | Fee/change policy identity or exclusive ownership disagrees |
| `PB208` | network/deployment | An artifact deployment uses another chain identity |
| `PB209` | profile/version | Incompatible execution requirements or unrecognised deployment-profile differences |
| `PB210` | signature policy | Signing domains disagree for one witness field |
| `PB211` | skeleton binding | A claimed global index does not exist |
| `PB212` | builder validation | The shared transaction skeleton or supplied evidence violates an artifact's metadata builder assumptions |
| `PB213` | closed typed role | A provider/consumer has the wrong ownership, physical source, schema, interface-bound artifact, or deployment identity |

Malformed schemas, unknown fields, duplicate artifact/claim identities,
unknown artifact references, non-canonical hashes, escaped paths, over-budget
inputs, and failed artifact admission are structural errors rather than
resolvable conflicts.

## CLI

```bash
cellc protocol bundle check protocol-bundle.json --json
cellc protocol bundle check protocol-bundle.json --output build/protocol-bundle.report.json
```

On success, `status` is `ok`, `conflicts` is empty,
`evidence.structural_verification` is `verified`, and every
`evidence.metadata_transaction_validation` entry is `ok`. On conflict, the
command exits unsuccessfully after writing the requested report so tooling can
inspect the complete conflict set. No signing or network operation occurs.

Only a passed report carries the `bundle_hash` that admits its bundle. A
failed report's `bundle_hash` is a digest of the bundle and its conflicts under
the domain `<bundle schema>#failed`. It identifies what failed and is never
the hash of the same bundle with its conflicts removed.

## Runtime adapter materialization

`cellscript_ckb_adapter::materialize_protocol_bundle_report` consumes the exact
JSON report emitted by `cellc protocol bundle check`. It independently:

- checks the report state, per-artifact standalone admission, and metadata
  transaction-validation coverage;
- recomputes the canonical resolved-bundle hash;
- parses the bundle with the compiler's own complete schema, so no role,
  recipient, network or policy constraint is dropped, and re-runs the
  deterministic `PB200`-`PB211` and `PB213` composition checks: a report that
  states `ok` above a conflicting bundle is refused;
- requires an `out_point` for every input and exact `data` bytes for every
  output;
- verifies committed witness bytes and preserves ordered inputs, outputs,
  witnesses, CellDeps, and HeaderDeps in a Molecule `TransactionView`;
- retains bounded-output-plan evidence in the canonical bundle while excluding
  it from Molecule transaction serialization;
- checks occupied output capacity and computes the capacity remainder as the
  candidate fee; and
- resolves each selected Lock or Type artifact to global and group-relative
  indexes, with the same complete serialized transaction hash attached to
  every group record.

Its `cellscript-protocol-bundle-materialization-v1` evidence records the raw
transaction hash, complete serialized transaction hash and byte size, input,
output, occupied-capacity and fee totals, and per-artifact Script Group
identity. Transaction serialization is `verified`; every group execution,
CKB-VM evidence, and chain evidence remains `not-executed`. Spawned verifiers
bind their exact code CellDep but are not misreported as direct CKB Script
Groups. Input capacity and the resulting fee are sourced from the bundle
skeleton until live Cell resolution verifies them.

`CkbSdkAcceptance::verify_protocol_bundle_live_inputs` first checks the
connected node's chain ID and genesis hash, then resolves every transaction
input with `get_live_cell(..., true)`. Each Cell must still be live and its
packed `CellOutput`, data hash, capacity, OutPoint, and order must match the
hash-bound materialization expectation. The resulting
`cellscript-protocol-bundle-live-resolution-v1` record changes
`capacity_source` to `live-node` and recomputes the fee from verified live
inputs. This is uncommitted live-state evidence; the Cell can still be spent
before submission.

`CkbSdkAcceptance::verify_protocol_bundle_live_dependencies` then resolves
every artifact code CellDep on the same connected chain. A direct code dep must
contain bytes whose CKB data hash equals the admitted ELF hash. A dep-group root
must decode as a canonical Molecule `OutPointVec`; every listed member must be
live and one must satisfy the artifact identity. Data, data1, and data2 Scripts
bind that data hash directly, while type Scripts bind the live code Cell's Type
Script hash. The dependency evidence is rejected unless the earlier live-input
record preserves every input observation and the exact materialized transaction
identity.

The signing path is an ordered state machine:

1. `protocol_bundle_ready_to_sign_evidence` requires exact live-input and
   live-dependency evidence.
2. `unlock_protocol_bundle_transaction` checks the preparation against the raw
   transaction hash, the hash of the complete unsigned serialization and its
   byte length before invoking the CKB SDK. Changing a witness, even without
   changing its length, requires a fresh preparation. After the SDK unlockers
   return, the adapter rejects remaining Lock groups, rechecks the unsigned
   binding, requires the same raw transaction, frozen raw slots and compiler-owned witness fields,
   and records the indexes of changed witness lock fields.
3. `dry_run_signed_protocol_bundle` executes those signed bytes and upgrades
   signature verification from pending to node-verified.
4. `test_signed_protocol_bundle` binds tx-pool cycles and the node-computed fee
   to the same signed serialization hash.
5. `submit_signed_protocol_bundle` checks that evidence before RPC submission
   and emits an explicitly uncommitted receipt.
6. `wait_for_protocol_bundle_confirmation` polls the canonical transaction
   location to a caller-selected depth, restarts if an observed inclusion
   disappears or changes, and emits `ConfirmedProtocolBundleTx` only after a
   final location recheck.

Private keys are never fields in the ProtocolBundle or its evidence. Hardware,
wallet, and software signers remain behind CKB SDK `ScriptUnlocker` interfaces.
Generated TypeScript builders expose the same rule through
`ProtocolBundleSigningRequest.privateKeysIncluded = false`. They also export
`bindClosedProtocolRole`, which requires every bound generated artifact to
expose the exact Molecule type/hash before producing a closed-role input. Their
`createProtocolBundleClient` rejects duplicate artifact IDs, wrong stage names,
and any bundle or raw-transaction identity change between stages. Each package
also exports `bindProtocolBundleArtifact`, which refuses a deployment ELF hash
different from the generated builder's admitted artifact hash.
Builder manifests bind the exact receipt/value schemas, fixed-width encoding,
target-profile hash, and existing ABI hash. `bindCheckedExactScriptHandle`
accepts a receipt/value returned by a successful bundle check only when its
role, entry, interface, typed semantics, ELF, profile, ABI, verified bundle,
deployment, and fixed-width shape match the generated artifact. Cryptographic
receipt/value recomputation remains the Rust checker's responsibility.
The compiler-side `script_handle::exact_script_handle_value_hash` function
computes the CKB Blake2b-256 literal consumed by source-level exact-handle
runtime helpers. It hashes the full fixed value, so changing any receipt,
interface, artifact, profile, ABI, role, or Script identity byte changes the
literal.
Successful bundle artifacts and closed-role participants emit that value as
`exact_handle_hash`; generated TypeScript binders retain it as `handleHash`.
For Type-hash artifacts, `deploymentLineHandleFromCheckedBundle` returns the
checked 386-byte active line value and its admission/code CellDep positions.
`deploymentLineHandleEvidence` projects those fields, the selected source, and
the exact `WitnessArgs.input_type` index into the evidence shape consumed by
`cellc tx validate`; the on-chain helper still recomputes the full handle hash
against its compiled literal.

Registry verified-build evidence makes that capability discoverable without
weakening admission. A release carries `protocol_bundle_schema`,
`protocol_bundle_artifact_binding_schema`, and
`protocol_bundle_runtime_adapter` only when its CKB ELF, compile metadata,
lowering record, and source map pass the standalone checker. The values are
exactly `cellscript-protocol-bundle-v1`,
`cellscript-protocol-bundle-artifact-binding-v1`, and
`cellscript-ckb-adapter`. The Registry rejects partial or unknown triples and
does not attach them to generic hash-bound executables or source-only
snapshots. Composition still re-admits the exact local files and, for action
entries, the generated builder manifest.

`CkbSdkAcceptance::dry_run_protocol_bundle` sends that exact packed transaction
to CKB `estimate_cycles`. A successful response emits
`cellscript-protocol-bundle-dry-run-v1`: every direct Lock/Type group is marked
`accepted-by-aggregate-estimate-cycles` under the same serialized byte hash,
and the aggregate cycle count is retained. The RPC does not expose per-group
cycles, so each group cycle field remains null and `cycle_attribution` states
that limitation. Spawned-verifier records remain `not-independently-observed`
unless later execution evidence proves that path ran. Dry-run evidence is
uncommitted and does not imply tx-pool acceptance or chain confirmation.

## Evidence tiers and remaining phases

The v1 offline report retains the standalone checker report and metadata
transaction-validation report for every artifact. Generated action-builder
manifests are admitted and exact selected-action projections are checked.
For Type-hash lines it also records structurally verified deployment-line
admission bindings. Adapter dependency evidence advances those bindings to
live-node observations without treating the uncommitted node response as final
chain evidence.
`transaction_serialization`, `ckb_vm_execution`, and `chain_evidence` remain
`not-executed`, with no exact transaction hash. This is the Phase 0
format/threat-model contract plus the builder-contract portion of Phase 1
offline composition. The adapter evidence advances a concrete report to a
byte-exact transaction while preserving the offline report unchanged.

Later bundle phases may add builder-selected live Cells, independently
attributed per-group cycles from a backend that can report them, and
product-specific finality policies. None is inferred by the closed-role
contract or the current adapter evidence.

The original compiler report remains offline structural evidence. Adapter
materialization, live resolution, dependency resolution, signed dry-run,
tx-pool, and submission records advance the same hash-bound transaction without
rewriting that report. Submission is still uncommitted. The versioned
confirmation record upgrades it only to an observed canonical inclusion at the
required depth and explicitly does not claim absolute finality.
