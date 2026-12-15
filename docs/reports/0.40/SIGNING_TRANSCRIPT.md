# Signing transcript acceptance record

This is a research checkpoint for [#145](https://github.com/CellScript-Labs/CellScript/issues/145).
The [native operation and signing session guide](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md)
defines the implemented scope.

## Authoring v17 acceptance

At [1cc0aca7](https://github.com/CellScript-Labs/CellScript/commit/1cc0aca72963cfc32ae3f50d6d7341f0986e9873),
both [conditional Type tests](../../../tests/support/proof_routes.rs)
passed with the pinned Co-Build verifier. The suite exercised the fixed
and framed packets, both signing routes and both builder modes. Each
route was replayed after a change to the wallet witness. The VM accepted
the completed transactions and rejected a signature copied between
the two routes with the same raw transaction hash.

The [wallet comparison](../../../tests/support/proof_routes/wallet.mjs)
reconstructed the pending requests and intermediate transaction hashes
from the authenticated preflight and wallet policy. It matched Rust's
final packed bytes. The fixture uses native signature verification and
checks the exact approved triples in JavaScript. A wallet integration
must supply its own signature verifier and policy decision.

The [CPC wire comparison](https://github.com/CellScript-Labs/cellscript-cobuild/tree/fd18caa87b9c93670efad1085a6eb4f79d8f5894/research/wire-widths-v17)
rebuilt the manual and typed readers under both assurance modes. All
four 24,448-byte ELFs were identical. The comparison also verified the
main Type image hash and size for five signed transitions on each of
the two recorded deployments. The signed transactions belong to the
control. The typed source produced the same executable.

The [reproduction instructions](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#reviewing-the-common-request)
cover the pinned verifier, VM tests and conditional node tests. Ordinary
test runs skip the cases that need the verifier ELF or a node.

The [CPC receipts](https://github.com/CellScript-Labs/cellscript-cobuild/tree/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17)
cover two fresh local deployments and an offline replay at the same
compiler revision. Both deployments ran initialization, migration,
hybrid authorization, rotation and exercise. The comparison matched
196 calls, ten Type images and 44 refusal codes and locations against
the previous study. Each deployment checked 76 preflights, 22 signed
reconstructions and 22 altered child exits. Both SDKs checked 68
checkpoints and 158 ordered approvals per deployment.

All ten submitted transactions reached one confirmation. The restored
client rejected a substituted body with the original raw hash in every
case. The offline replay matched process events, exit status and packed
layouts byte for byte. Node admission and inclusion were observed during
the fresh runs only.

The [seven-entry Co-Build driver](https://github.com/CellScript-Labs/cellscript-cobuild/tree/5d918b433816175ae47929985ff7498e3d9342e2/research/checked-v17)
now uses this verifier replay. Both the archived and fresh runs passed.
The fresh pair is part of the [20-project node comparison](TRANSLATION_REPLAY.md#fresh-signed-transactions).
Only the CPC entry of these seven ran on those two nodes.

## Conditional signing on local nodes

The [conditional signing tests](../../../tests/support/proof_routes/node.rs)
use the [26e10420 compiler and SDK](https://github.com/CellScript-Labs/CellScript/commit/26e10420668a6bcc2bee9643d41eee0b70e41510),
Rust 1.97.1, Node.js 22.23.2, ckb-sdk-rust v5.1.0 and
[CKB 0.207.0](../../../scripts/ckb_acceptance_pin.json). Each of two fresh
integration nodes deployed a policy Type and the pinned Co-Build verifier.
Both used the genesis secp256k1 sighash code and data. The fixture checked
the live bytes of each dependency before signing.

The first proof selects the next message domain and whether a cosigner
is required. Both routes finish with an ordinary wallet signature. Each
row below uses the same raw transaction for both routes. The compiled
and independently checked builders agreed on the complete signed bytes
for each route. The node cycle estimate and pool test agreed for all
16 distinct signed candidates. These are whole-transaction measurements.

| Packet | Proposal | Single approval cycles | Joint approval cycles | Committed route |
| --- | --- | ---: | ---: | --- |
| Fixed | Create | 8,836,548 | 12,377,954 | Single |
| Fixed | Spend | 8,798,721 | 12,397,675 | Single |
| Fixed | Before extension | 8,799,382 | 12,387,183 | Neither |
| Fixed | After extension | 8,835,023 | 12,381,951 | Joint |
| Framed | Create | 9,415,387 | 12,983,749 | Single |
| Framed | Spend | 9,419,850 | 12,990,598 | Single |
| Framed | Before extension | 9,402,064 | 12,981,973 | Neither |
| Framed | After extension | 9,436,975 | 12,980,299 | Joint |

Each chain committed three consecutive transactions after deployment.
The native signer created the Type on an output. The generated wallet
rejected that initial untyped input and replayed the later spends.
The [extension](../../../tests/support/proof_routes/extension.rs) changed
the head witness's `input_type` from `left` to `next`. Replaying a
checkpoint retained the Type approvals in the extra witness. Only the
wallet signed again. Each submission used the signed session adapter.
After two confirmations the test fetched the canonical block, compared
the packed transaction including witnesses and checked input consumption
and output contents.

The [wallet restart test](../../../tests/support/proof_routes/node/restart.rs)
uses a new process for each combination of packet, route and builder.
An initial attempt to recreate the package under a second absolute path
changed the metadata source path and source hash. The builder manifest
then bound a different preparation. Resuming the original checkpoint
failed on both policies even though the unsigned transaction bytes matched.

The eight wallet processes now receive the original artifact files.
The compiled-source builder checks a fresh compilation at the original
locked location. The independent builder admits the copied files without
the source package. Both read the live Cell and dependencies from the
node and replay the policy with the pinned verifier. Each process first
restores the complete `left` approval for its own preparation. It must
reject that approval on `next` and reject both crossed checkpoint
commitments. The revised partial checkpoint restores two or three Type
approvals. The process reconstructs the single remaining wallet request
and verifies the signed transaction in the VM. The parent checks the
response against its own request before using it. The test supplies
commitments separately through the process environment. It does not
exercise durable storage or recovery after an uncertain submission.

The nodes rejected 25 altered candidates during estimation. Ten stale
wallet signatures failed in the Lock with exit −31. The fixture signed
the other 15 candidates with a fresh wallet so the Type could run.
Six nonzero unused slots returned 114, six altered cosignatures returned
113 and three malformed length words returned 111. Each check required
the expected group and code hash. These local trials use fixture keys
and a single decision among preauthorized plans. They establish no
production equivalence or absolute finality. They are counted separately
from CPC rotation and the 20-project comparison.

## One proof key and two approvers

The [same-key Type](../../../tests/support/proof_routes_same_key.cell.in)
checks one BIP340 proof key before selecting the second signer from
the first byte of the signature. Two valid responses to the same
first request choose different second keys. All three Type calls
use the same ordered sites and widths on both routes. The second
digest covers the first seal and the third covers both earlier seals.
Both routes require the same final cosigner and ordinary wallet.
The first signer is authorized to choose either approver. This choice
is controllable by the signer and supplies no independent randomness.

This run used the [8ce2dff0 compiler and SDK](https://github.com/CellScript-Labs/CellScript/commit/8ce2dff0e2da4d9f5efaff40c365bbdfd9a1e5f6)
and the [conditional replay commands](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#reviewing-the-common-request)
with the same CKB and verifier pins as the fixed and framed trials above.
The checker recovered the three domains with optimization enabled and
disabled. The two builder modes produced the same signed bytes on each
route. The table gives whole-transaction cycles from both node estimation
and pool admission, with each signed candidate counted once.

| Proposal | Even first byte | Odd first byte | Committed route |
| --- | ---: | ---: | --- |
| Create | 12,389,621 | 12,353,590 | Even |
| Spend | 12,396,522 | 12,362,470 | Even |
| Before extension | 12,409,944 | 12,392,961 | Neither |
| After extension | 12,395,968 | 12,383,503 | Odd |

Four fresh wallet processes restored three Type approvals each across
two routes and two builders. The node confirmed three consecutive
transactions. Five stale wallet signatures failed with Lock exit −31.
The [crossed approvals](../../../tests/support/proof_routes/same_key.rs)
use the other approver's genuine signature over the correct digest.
The fixture recomputes both later signatures. All six such candidates
and six damaged final approvals failed with Type exit 113. Separate
VM probes required a successful first verifier, second verifier exit 1
and no third call for the crossed approval. The generated wallet
also rejected stale responses from the opposite route, including a
route change during final wallet review.

## Ordered Co-Build and standard Lock reads

The [Co-Build replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/4cfbb8a14b2b4fd77e1992b1a7552e07a5e7dca2/research/guest-reads-v17)
and [mixed Lock replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/ddb6f46a7cd64ce7f5c16c0c47719ca8dc879337/research/mixed-reads-v17)
used [88c25a0f](https://github.com/CellScript-Labs/CellScript/commit/88c25a0f9511b1ae1329a76b8d86f34b1320374c).
The archive and two fresh local runs had 36 distinct confirmed spending
transaction hashes. Each run confirmed five spends with each of the
original and translated message Types and two in the mixed case.
The following counts describe one run. Lock groups include individual
replays of peers that whole-transaction verification may skip.

| Cases | Groups | Lock refusals | Observed calls | Message updates | Altered traces refused |
| --- | ---: | ---: | ---: | ---: | ---: |
| Two message Types, three Co-Build domains | 70 | 14 | 2,134 | 604 | 840 |
| Co-Build and standard secp256k1 | 16 | 4 | 341 | 68 | 192 |

The two studies checked 28 transaction refusals per run. Each observed
Lock matched the exit and cycles of the uninstrumented group. The checks
bound the resolved Cells, program images and ordered bytes delivered by
the guest syscalls to independent message reconstruction and signer
recovery. Guest hash state writes remain outside this observation.
Appending a second order changed the packed transaction and the first
descriptor while preserving the first order's signed updates and digest.

Both generated SDKs reproduced the final mixed burn. The two Locks
cover the same 44-byte extra with different length prefixes, u64 for
the standard Lock and u32 for Co-Build. The application checks equality
with the operation in the standard group's input type. Replacing the
entire WitnessArgs changes that operation and the standard digest.
An additional VM control replaced only the 65-byte standard seal. Both
digests stayed fixed, the standard Lock returned −31 and Co-Build
accepted. Replacing only the Co-Build seal gave 0 and 5 respectively.

## Ordered post-quantum verifier reads

The [ML-DSA and Falcon replay](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/0cba0ce902d9bdf4027884cb47128b0fa7e4d5f2/research/guest-reads-v17)
and [SLH-DSA replay](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/1a31e4e519d5b8b135a267197c8ad173b04a3b38/research/guest-reads-v17)
used the [8ce2dff0 compiler and SDK](https://github.com/CellScript-Labs/CellScript/commit/8ce2dff0e2da4d9f5efaff40c365bbdfd9a1e5f6).
Each tested its checked-v17 archive and a separate fresh private-chain
deployment. The two sets together cover eight deployments, nine verifier
identities and 32 distinct confirmed spends, including 16 historical
spends. The 48 successful groups and 112 rejection controls exercise the
direct Lock and the translated policy with a pinned exec target.

The receipt test observes the bytes returned to guest memory by the
locked CKB scheduler. It compares the group, program, offset, requested
and returned lengths, status and byte range for each read. The original
unobserved group must have the same cycles and exit. Each accepted
transaction must match its node cycle count. Both generated wallets,
the independent checker and the original signer agree on the accepted
messages. The expanded records distinguish delivery order from framed
digest updates and keep the authority policy hash separate.

Of 160 cases, 152 entered the external program and 146 delivered the
full message. With no Lock field, eight policies stopped before exec
and six direct ML-DSA or Falcon groups stopped before full delivery.
Two direct SLH-DSA groups read the message before refusal. The 96 other
controls damage a signature or change a covered field. The observer
rejected 1,104 changes to recorded reads or exec arguments. These checks
cover the pinned programs and observed inputs. They cannot observe
internal writes to the external programs' hash states.

## Paired ranges and domain checks on v17

The [1d908b73 compiler](https://github.com/CellScript-Labs/CellScript/commit/1d908b7396d95654b7be3c02e2c935e4cb0e6fde)
reproduced both the [paired ranges](https://github.com/CellScript-Labs/cellscript-cobuild/blob/5d918b433816175ae47929985ff7498e3d9342e2/research/paired-spans/paired.json)
and [explicit vectors](https://github.com/CellScript-Labs/cellscript-cobuild/blob/5d918b433816175ae47929985ff7498e3d9342e2/research/paired-spans/expanded.json)
measurement files byte for byte. The ten-project replay recovered 98
messages. Together with 54 controls they exercised 12 domains. The VM,
native evaluator and generated wallet agreed on the digests. The wallet
also matched the ordered reads, exclusions and descriptor hashes.

| Cases | Paired minus explicit ELF bytes | Group cycles | Instructions |
| ---: | ---: | ---: | ---: |
| 62 | 0 | 0 | 0 |
| 6 | −768 | −304 | −81 |
| 72 | −896 | −356 | −95 |
| 12 | −704 | −278 | −74 |

Peak stack, touched pages and syscall counts matched on every pair.
All 62 default-domain ELFs also matched the fixed gather. The guest
hashed messages assembled on the host. Original signer authorization
and resolution of legacy fields inside the guest are separate tests.

To repeat the comparison, follow the [pinned driver](https://github.com/CellScript-Labs/cellscript-cobuild/blob/5d918b433816175ae47929985ff7498e3d9342e2/research/paired-spans/replay.sh)
with the v17 compiler above for the two current builds. Use the archived
`before.json` for the earlier compiler. Keep the original positive checks.
For both v17 builds replace the final domain mutation in the staged
`replay.mjs` with the following assertions inside the case loop.

```js
const site = signingTranscripts[0]
assert.deepEqual(site.constraints.personalization, {kind: 'literal', bytes: [...input.personalization]})
input.personalization[0] ^= 1
const error = site.personalization.kind === 'ckb-default-hash' ? /fixed transcript domain/ : /typed hash operation/
assert.throws(hash, error)
assert.throws(() => sdk.reviewPackedTranscript(0, packed, input), error)
```

The historical driver expected another digest when a non-default
domain changed. The [v17 SDK](../../../src/cli/transcript_builder.ts)
checks the literal bytes even for a local vector. Both APIs rejected
the changed domain for all cases. The [CLI regression](../../../tests/cli/protocol.rs)
also checks that changing one bit changes the unconstrained hash.

The [CPC wire reader](https://github.com/CellScript-Labs/cellscript-cobuild/tree/5d918b433816175ae47929985ff7498e3d9342e2/research/wire-widths-v17)
and its control produced the same 24,448-byte ELF on both builder paths.
Its SHA-256 matched all ten Type images observed during two separate
local deployments at [26e10420](https://github.com/CellScript-Labs/CellScript/commit/26e10420668a6bcc2bee9643d41eee0b70e41510).
This comparison reused the execution records from those deployments.

## Evidence by layer

* [Dual-role iCKB Logic](https://github.com/CellScript-Labs/cellscript-ickb/tree/b6d7aa78a2c3deeec99588034d17a630c607d5e5/research/logic-admission/pc-relative)
  at b36b56f88 passed independent checking and two paired deployments.
  Deposit, mint and withdrawal request invoked Logic. Both modes rejected
  native admission for the external-only transfer.
* Two clean exports at [cae740f44](https://github.com/CellScript-Labs/CellScript/commit/cae740f44ecd1664331f320bfbfec4c02bce860b)
  matched on all 187 stable execution records, including the records from
  the [independent replay](https://github.com/CellScript-Labs/cellscript-ickb/blob/e992113b6d6c00d066a458a60093f9b1205da9ad/docs/DEFAULT_040.md).
  Both sides accepted 37 and rejected 150. Numeric exits differed between
  the two implementations on 144 rows. The [0.40 regression checks](../../CELLSCRIPT_TEST_RESOURCE_BOUNDARY.md)
  require exact stable evidence and reject a production claim. The historical
  production matrix and claim checks remain separate.
* Run `cargo test --locked -p cellscript --test structured_vectors personalized_default_hash`
  to compare the optimized 16-byte default literal with a direct gather.
  The test requires identical ELF bytes and typed sites. It keeps the
  original helper for shared locals, adjacent domain values and disabled
  passes. This comparison excludes other domains and signature verification.
* [99f05c375](https://github.com/CellScript-Labs/CellScript/commit/99f05c3753516c0dd2d7020bfcc36b8b8d6aa1b6)
  adds personalized BLAKE2b-256 for bounded ranges of the packed transaction.
  The typed record identifies its operands. Signer policy must authenticate
  their concrete values.
* [5f47d0dbf](https://github.com/CellScript-Labs/CellScript/commit/5f47d0dbff8c6b6ca066f1cf95e5d26cfd7d6310)
  adds prepared sessions. The adapter tests exercise three ECDSA signers,
  two parallel requests, one dependent request, resize, rollback, partial
  replay and an explicitly permitted extension on synthetic resolved Cells.
  Application callbacks retain authority over scope and verification.
* [Historical message replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/e5932c83ad684b2ae5feee1f0eb87646b1762d3f/research/signing-transcript)
  covers 98 distinct messages across ten original studies, plus 54 controls.
  The host recovers the original preimages. A neutral CKB-VM fixture checks
  the resulting bytes. Rust and generated TypeScript reproduce all digests.
  This evidence stops at digest parity.
* [Signed policy](https://github.com/CellScript-Labs/cellscript-cobuild/blob/e5932c83ad684b2ae5feee1f0eb87646b1762d3f/research/signing-transcript/receipt.cell)
  checks the last 8,193 bytes under an experimental domain. Two independent
  deployments each committed mint, rotate and burn on CKB 0.207.0. The
  standard wallet signs the native table and the extra. A stale signature
  fails at the Lock with −31. A fresh signature over incorrect material
  fails at the Type with 5. The two groups in rotation share one 255-byte
  WitnessArgs. This experiment uses the ordinary wallet path.
* [Three-party signing sessions](https://github.com/CellScript-Labs/cellscript-cobuild/tree/ddc41ca18eb532e9754eb542b9c1e4cea9cbed7a/research/signing-stages)
  use the adapter at 94d1d21b4 on two local CKB 0.207.0 deployments.
  The approver signs the raw transaction. Two independent standard wallets
  then cover that extra witness. Both assurance modes produce identical
  signed bytes. Each holder burns alone. Four transactions committed and
  twelve controls failed at their expected groups. Separate VM runs matched
  the node totals including the external verification child. This receipt
  uses fixed seals and singleton input groups.
* [CPC rotations](https://github.com/CellScript-Labs/cellscript-cobuild/tree/eb756b1a847ce9b97dd7bdf27abf6123f271d1cc/research/signing-stages/cpc)
  at 871f2c9e5 use a single data2 Type and the pinned Fiber auth child
  for recoverable ECDSA and BIP340. Two fresh local CKB 0.207.0 chains
  each committed creation, migration, hybrid activation, joint rotation
  and a successor approved by the replacement keys. The node and VM
  agreed on all 32 refusals. Developer and Architect reproduced the
  same signed bytes. The generated SDK matched each message and descriptor.
  The Type uses 24,568 ELF bytes and 17,568 observed stack bytes. The
  two four-approval transactions cost 7,407,790 and 7,374,686 cycles,
  including the wallet. This profile exercises two classical algorithms.
* [Wallet review and cost traces](https://github.com/CellScript-Labs/cellscript-cobuild/tree/eb756b1a847ce9b97dd7bdf27abf6123f271d1cc/research/signing-transcript)
  at 871f2c9e5 reproduce all 152 earlier records, including the original
  fixture cycles. The 62 default-domain pairs also establish the breakdown
  of the cost difference under an independent Type group trace.
* [Reframed CPC requests](https://github.com/CellScript-Labs/cellscript-cobuild/tree/eae539ced669e1cad5949c8b703118ab06c5609d/research/signing-stages/cpc)
  at a5c6ac439 add two fresh deployments and recheck both earlier ones.
  Each one-byte reservation grows to the width required by its verifier.
  In joint rotation the extra grows from 24 to 342 bytes before the wallet
  signs. Both reservation strategies and both assurance modes reproduce
  the same final bytes per transaction. The four deployments total 20
  committed transitions and 64 refusals. The final verifier encodings
  have fixed sizes. Host tests separately cover variable bounds, a shorter
  seal, repeated reads and a changed descriptor with an unchanged digest.
* [Default gather comparison](https://github.com/CellScript-Labs/cellscript-cobuild/tree/c5e023d8f1830f184717ae6f853f79652e058ef0/research/signing-transcript#default-domain-specialization)
  at [202614e86](https://github.com/CellScript-Labs/CellScript/commit/202614e869501825a016c84fee7f240eda5705e3)
  meets the matched one-span budget for all 62 default-domain inputs.
  The direct gather and the explicit private literal produce identical
  ELF files. The remaining 90 measurements reproduce the earlier records.
  This experiment covers host-resolved preimages.
* [Partial rotation extension](https://github.com/CellScript-Labs/cellscript-cobuild/tree/c5e023d8f1830f184717ae6f853f79652e058ef0/research/signing-stages/cpc#partial-rotation-extension)
  at the same compiler revision adds two deployments. The application
  permits only a resize of the fourth reservation. It retains the first
  three verified approvals, requests the fourth again and asks the wallet
  last. The six deployments total 30 committed transitions and 96 refusals.
  No input or output changes are authorized by this experiment.

## Authoring v16

* [ML-DSA and Falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/fd52a2ed966cc80f5560214167c1a25e89045611/research/resolved-group)
  and [SLH-DSA](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/8fb657c224d2ea11c2dedd7f4a6e543869068c19/research/resolved-group)
  at 7c593a89b reproduced 24 signer messages in the first series and
  another 24 with fresh keys. The fresh series recorded four deployments,
  16 signed spends and 56 expected refusals. Resolved group coverage
  distinguishes non-adjacent continuations, extras and both encodings of
  empty or absent type fields. The pinned external programs verify
  signatures. Different payload sizes across algorithms do not prove
  variable-length verification within one algorithm.

* The [two-party extension](https://github.com/CellScript-Labs/cellscript-cobuild/tree/3737467557f18cff95dc303ed75405541b94df1c/research/segment-coverage)
  at 836d0300d independently reconstructed 20 signer records per deployment
  across the two ordinary modes and a counted exchange. Two fresh local
  chains each committed ten signed transactions and refused 22 controls.
  The first witness at slot 1 was preserved byte for byte when the second
  input was added. Changing a seal or encoded count while keeping the
  previous message selection preserved the digest but failed the
  extension check. The original Locks enforce signatures. Application
  code authenticates the selection and permits this particular suffix.

* The [mixed deployment](https://github.com/CellScript-Labs/cellscript-cobuild/tree/8389e71512e6cb4f43157f5b4a6794c702c2bfde/research/resolved-coverage)
  at 9821163c6 recovered five ordered signer messages across original
  Co-Build and standard wallet Locks. The new Type used 2,328 ELF bytes
  and 5,760 bytes of peak guest stack. The node committed the joint mint
  at 3,057,752 cycles and joint burn at 4,808,062 cycles. The application
  checks the duplicated intent. Each checkout validates its own admission
  binding because source paths affect materialization.
* The [paired-range replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/e78f34c9ba0af912c45a8ead5043b3542a0cde5c/research/paired-spans)
  at 0669ae95e reproduces all 152 descriptors and digests. All 62
  default-domain cases match the explicit vector and fixed gather ELF
  byte for byte. The other 90 save 278 to 356 group cycles against
  explicit vectors with identical stack and touched page counts.
  The guest hashes host-resolved messages. Independent Cargo targets
  keep one pinned compiler from reusing the other compiler library.
* Two [fresh CPC deployments](https://github.com/CellScript-Labs/cellscript-cobuild/tree/e78f34c9ba0af912c45a8ead5043b3542a0cde5c/research/paired-spans/cpc)
  on the same pin committed ten transitions and refused 32 controls.
  Both SDK modes agree. The first failing groups and exits match the
  prior controls. The 24,072-byte parent has a different data hash.
  Peak guest stack remains 17,520 bytes. Offline replay reproduces both
  receipts, including the external verifier costs.
* The [v3 session study](https://github.com/CellScript-Labs/cellscript-cobuild/tree/885d13e2c5d4f08e086b0f1ed4aecd5d0c0b570b/research/session-v3)
  at db1f3b86c adds two fresh deployments, ten committed transitions
  and 32 refusals. Together with the preceding pair, the replay covers
  four deployments, 20 transitions and 64 refusals. Both generated SDK
  review modes checked the wallet descriptors. The Rust and TypeScript
  tests distinguish a direct 32-byte message from a digest and bind
  framing, presence and order. The node study uses the CPC prehash
  profile. Direct-message and interleaved-frame tests in that study
  exercise the host.
* The [typed argument](https://github.com/CellScript-Labs/cellscript-cobuild/tree/81c06b42d9ecef0d3ee6ff3b17a323c2e5b6340a/research/typed-arguments)
  and [admitted builder](https://github.com/CellScript-Labs/cellscript-cobuild/tree/2135f81dc98e23fdb9422567d2577fdea4bcc837/research/bound-builder)
  studies each add two fresh CPC deployments, ten commits and 32
  refusals. They check the packed transaction length expression,
  personalization and policy identity against the prepared request.
  The latter binds the manifest to the admitted executable and assurance
  mode. Historical replay is counted separately in both studies.
* The [browser compiler](https://github.com/CellScript-Labs/cellscript-website/commit/3d449e1252707405adebbe610bb77ff06e6166f7)
  built at 0669ae95e passes 61 browser tests including the paired call
  and rejected old spelling. It occupies 990,264 bytes compressed.
  Browser summaries omit executable admission evidence.

### Framed reads and signing session v4

At [995ca5b1a](https://github.com/CellScript-Labs/CellScript/commit/995ca5b1a7564267bf98fcbc84f9eacca27f10b1)
the packed reader streams raw, u32-LE and u64-LE operations in order.
A framed zero-length read contributes its length word. The operation
list is mandatory in both the runtime record and the independent
projection. Session v4 binds each frame to its actual read. A prehash
and a direct message of the same width remain different requests.

* [Two Type groups](https://github.com/CellScript-Labs/cellscript-cobuild/tree/59aefe42ea1f190853205b6403eca305a3bffd41/research/interleaved-frames)
  covered an 8,193-byte extra witness in three reads, including an empty
  middle read. Two isolated deployments recorded six signed operations
  and twelve refusals.
* [Three-party approval](https://github.com/CellScript-Labs/cellscript-cobuild/tree/af23a0c735c976ac017ebf3514a4f6af2aa529ae/research/framed-approval)
  used the framed raw transaction and grew a one-byte reservation to a
  65-byte seal. The two wallets then signed the final extra witness
  independently. Two deployments committed four transitions and rejected
  fourteen controls. Omitting the empty frame failed at the Type even
  with fresh wallet signatures. The [CPC rerun](https://github.com/CellScript-Labs/cellscript-cobuild/tree/af23a0c735c976ac017ebf3514a4f6af2aa529ae/research/framed-approval/cpc)
  added ten commits and 32 refusals across two fresh deployments.
* Rebuilding the 69 entries in the twenty linked authoring studies
  reproduced the ELF bytes, EffectFacts and 2,421 ProofPlan records from
  ac132ff69. For each entry, compile with explicit `--artifact-assurance
  compiled` and `--artifact-assurance independent`, then run
  `gen-builder --target typescript` on each metadata file and `npm test`
  in each generated package. The verified bundle ID appeared only in
  independent mode. Both modes agreed on the interface, runtime ABI,
  typed semantics, signing domains, action and Lock descriptors, view
  handles and witness contract. Each mode recorded 480 passes and 348
  conditional skips, including action-only tests for 30 Lock entries.
  These are SDK generation checks. They add no signed transactions.
* The [browser bundle](https://github.com/CellScript-Labs/cellscript-website/commit/d83d67205219c28baf80668a11eaf3540e8265c6)
  passed 62 tests on a clean checkout and occupies 999,615 bytes
  compressed. Its metadata summary grants no signing authority.

### Direct messages and variable signer responses

The [direct approval](https://github.com/CellScript-Labs/cellscript-cobuild/tree/78b75e8abe3237309338617764017710ddcc5547/research/direct-approval)
and [DER approval](https://github.com/CellScript-Labs/cellscript-cobuild/tree/78b75e8abe3237309338617764017710ddcc5547/research/direct-approval/der)
use [2150ee262](https://github.com/CellScript-Labs/CellScript/commit/2150ee262aebf8ef28f4c8f4e3b478286eb8b7cd).
Four disposable CKB deployments recorded eight signed transitions and
34 refusals. All four archives reproduced the group costs and signatures.
The first pair passed 624 bytes directly to a Schnorr signer. The other
pair produced 70- and 71-byte ECDSA responses under one bounded DER policy.
Both wallets used the actual final witness in each case. Signing the
wrong message or truncating a DER signature failed at the Type even when
the wallets signed the changed witness correctly.

Each application checks authority and verifies signatures using libsecp256k1.
The zero-argument child reads the transaction and verifies with k256.
The independent checker covers the parent invocation. The generated
builder can reconstruct the host request without claiming a guest hash
operation. Repeating the 69-entry comparison at 2150ee262 reproduced
the same executable and proof results and the same SDK test counts.

## Selector handling and witness costs

The [compact CPC call](https://github.com/CellScript-Labs/cellscript-cobuild/tree/1c6f5572d7548bd000e4fb747f9f94d65215afe4/research/compact-cpc)
uses named byte selectors and one verifier invocation. With signed bytes
held fixed in separate VM contexts, each of ten successful pairs saved
5,773 to 29,184 cycles. Twenty negative pairs preserved the failing group
and error code. The parent shrank by 424 ELF bytes with the same 17,520-byte
peak stack. Two fresh Data2 deployments committed ten transitions and
rejected 32 controls. These deployments have their own identities.

The [ML-DSA and Falcon guard](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/1f1d6d123a36d2c6a35d13c3a0a2cbf1bb10f0f6/research/checked-extent)
saved 426 cycles in each of two fixed-identity series of 78 signed pairs.
With independent Data2 identities the changed messages increased total
cost by 386 cycles over 78 pairs. Nine pairs cost more in the external
verifier. The eight parents each saved 16 ELF bytes with unchanged stack.

At [3be316820](https://github.com/CellScript-Labs/CellScript/commit/3be31682008ad58af489b716f657d223c036a523)
the compiler checks unsigned constants at declaration. The
[browser bundle](https://github.com/CellScript-Labs/cellscript-website/commit/78207cbd7c73f438fed123efb4f4900699385a7b)
passed 63 tests including rejection of a cast in an unused constant.
Against ac132ff69 the 69 entries across twenty repositories retained
identical ELF, EffectFacts and 2,421 ProofPlan records. Each generated
SDK mode passed 480 tests with 348 conditional skips.

## Independent proof lengths during CPC rotation

The [variable-width CPC study](https://github.com/CellScript-Labs/cellscript-cobuild/tree/dff65104d8a68347de1386483a2da24ee0dfe1bb/research/framed-cpc)
at [b833c00f7](https://github.com/CellScript-Labs/CellScript/commit/b833c00f7339d0f7695348da051abe2381203d3e)
committed ten transitions and refused 44 controls on two disposable
chains. Both archived replays reproduced the complete receipts. A
four-party rotation mixed 70- and 71-byte DER signatures with two BIP340
approvals. The wallet signed the final 427-byte extra. The rotations used
16,713,722 and 16,775,491 cycles. A malformed second length failed at
the Type with 47. A correctly framed but truncated proof failed with 48.

The parent binds the external k256 program, checks the framing and passes
the exact prehash, selector, proof and key identity. The application
verifies signatures independently using libsecp256k1. The new receipt and
verifier identities belong to these deployments. The fixed-width control
uses another verifier. Differences in total costs cannot isolate the
effect of framing.

## Generated wallets on resolved transactions

[758b09883](https://github.com/CellScript-Labs/CellScript/commit/758b09883a25d93f3bf267e7c727b78539db5910)
adds TypeScript review of four Lock profiles. Both assurance modes
reproduced 49 archived reviews and passed 132 controlled changes each.

* [Co-Build](https://github.com/CellScript-Labs/cellscript-cobuild/tree/64bd42d3642aa35a607eb8a8d75d8020cef27701/research/wallet-coverage)
  compared five full traces including rejected placement and twenty
  records covering the original and translated transactions. Each of
  the latter checked changed owner, OutPoint and personalization.
* [ML-DSA and Falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/be46b0a74d815c032dfb63155b4b9072dd63248c/research/wallet-coverage)
  checked 18 profiles on 12 transactions.
  [SLH-DSA](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/baa9e4918f94f45448428b255e33e49109eb478b/research/wallet-coverage)
  checked six profiles on four transactions. Each distinguished a seal
  edit from a changed resolved data value and a mismatched OutPoint.

Against ac132ff69 all 69 entries across twenty repositories retained
identical ELF, EffectFacts and 2,421 ProofPlan records. Every entry passed
independent artifact verification. Each mode passed 480 generated tests
with 348 conditional skips. These checks replay historical transactions.
The node receipts and verification outcomes belong to their original
deployments.

## Funding and revocation

[Two channel trials](https://github.com/CellScript-Labs/cellscript-fiber/tree/d228382f23d5a422b47ef38f2a3ca7f7c0cfe354/research/wallet-coverage)
with [3ad953ee9](https://github.com/CellScript-Labs/CellScript/commit/3ad953ee927f105fa5ad27ac76dac334c06f6f1a)
reproduced 28 signing requests in each generated SDK mode. Each local
chain committed deployment, opening, and five transactions for each
implementation. Four dependency reorder dry runs succeeded across both
chains. All 32 negative controls failed at the expected group. The opening
wallets sign equal digests with distinct descriptors. Revocation signs
output zero, its data, the first 28 Lock argument bytes and a big-endian
version. A higher version changed the digest and failed the old signature
in the independent host verifier. The earlier version failed on the node.

The translated funding Lock used 1,398,927 and 1,386,718 cycles for the
first commitment. The two translated revocations cost 1,425,097 and
1,447,297 cycles. These include external cryptography on distinct
messages. Original and translated protocol exit codes still differ
on several refusals. Neither trial changes the recorded failure boundary.

The twenty-repository check on this pin preserved the same 69 ELF,
EffectFacts and 2,421 ProofPlan records as ac132ff69. The generated
packages passed 480 tests per mode with 348 conditional skips. The
new field projections have no guest allocation.

## Typed operations and wallet selection

[e4e1b0984](https://github.com/CellScript-Labs/CellScript/commit/e4e1b0984bea2fb8e41606f11e753755e867b8e4)
requires a kind on every signing site. Across twenty repositories all
69 independent artifacts retained their ELF hashes, entry EffectFacts
and 2,421 existing ProofPlan records. The two channel Locks and their
two diagnostic entries each gained one checked raw projection, for
2,425 records. Both assurance modes agreed on all operation lists. The
138 generated packages passed 480 tests per mode with 348 conditional
skips per mode.

* [Channel selection](https://github.com/CellScript-Labs/cellscript-fiber/tree/e6878f051c6250d208b6cde6e2996d74a9bac87a/research/typed-signing)
  used two fresh development chains. Each committed deployment, opening
  and ten transitions. The 28 requests in each assurance mode cover
  four opening wallets, twenty raw projections including four dependency
  reorder dry runs, and four packed revocations. The commitment Lock
  uses index one for settlement and zero for revocation. The host
  selects that branch. All 32 node controls rejected.
* [CPC selection](https://github.com/CellScript-Labs/cellscript-cobuild/tree/6c54d37b3ffdf321ce4212dbf5741aa92143b308/research/typed-cpc)
  refused a missing kind and a raw replacement under both builder
  bindings. Ten transitions committed and 44 controls rejected on two
  new chains. Rotation used 16,744,862 and 16,700,264 cycles including
  four children and the standard wallet. Both the Type and verifier
  kept their earlier executable identities.
* [iCKB replay](https://github.com/CellScript-Labs/cellscript-ickb/tree/5b0039988a66ccf0cfa6b381c1e9d2641fc40e78/research/v16-candidate)
  reproduced 37 accepts and 150 refusals twice. The candidate retains
  the 173 artifact identity differences and two first-exit changes
  against 0.36. It remains `NOT_PROVEN`. The historical benchmark and
  claim manifest have not changed.

[4b653752c](https://github.com/CellScript-Labs/CellScript/commit/4b653752c8dafea7e0f4ea74c067bb3c1440216a)
adds a [Lock operation replay](https://github.com/CellScript-Labs/cellscript-fiber/tree/64a407196a8f52a22f764cc52bd051119ccc62b8/research/lock-bindings)
of ten signed spends and two dependency reorder dry runs from the
channel trials above. Both modes checked the resolved input, admitted
builder, selected operation, ordered updates and digest. Rebuilding
in a different directory changed the bundle hash through the source
path. Each replay recomputed its binding from its own manifest before
comparing path-independent fields. Application code selects the branch.
These host checks add no new node transactions.

### Observed execution and deployed policies

Four studies at the same `4b653752c` pin compare the application choice
with execution or a concrete deployment. Each fresh chain used CKB 0.207.0.

* [Fiber VM replay](https://github.com/CellScript-Labs/cellscript-fiber/tree/873b41a05cb8d0cc91fe2a86e24c64f3b16d6a39/research/executed-operations)
  observed the actual helper calls and returned digests in the twelve
  channel cases above. Funding and settlement used the raw projection.
  Revocation used the packed operation. Fourteen controls failed before
  hashing. Two incorrect funding signatures produced the expected
  digest and then failed with exit 110.
* [CPC rotation](https://github.com/CellScript-Labs/cellscript-cobuild/tree/626653141621d9ba7d4d1b861191d27bd8a8a35f/research/executed-cpc)
  used two fresh deployments, ten signed transitions and 44 refusals.
  Each rotation computed one digest and loaded four verifiers with
  ordered proof lengths 103, 96, 104 and 96 bytes. The diagnostic replay
  compared each argument with the actual witness and the SDK reviews.
  The transactions took 16,750,455 and 16,751,016 cycles including the
  wallet. The Type used 17,760 peak stack bytes in each trial.
* [ML-DSA and Falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/64b1db711fed902a7dc1faae0526fec500ca2f96/research/deployed-review)
  and [SLH-DSA](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/4bc11dd2155af8aeb2268395d72b5426fd3bb939/research/deployed-review)
  added four deployments, 16 signed spends and 56 refusals. Both SDK
  modes agreed on 24 requests. Wallet selection checked the resolved
  Lock, deployed code and verifier OutPoints. The upstream Lock served
  as its own verifier. Translated policies delegated signature checks.

The observers check the paths taken by these signed transactions.
Predicting the active branch before signing remains a separate obligation.

### Checks before signer dispatch

The current CPC review requires VM load and exit events for each verifier
under one shared signing hash. The proof-selected review requires a new
hash for each member. Both use the [same observer](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/signing/verifier.rs).
The v17 results above cover both paths. Earlier measurements below cover the
observers and compiler revisions identified in each study.

The [CPC driver](https://github.com/CellScript-Labs/cellscript-cobuild/tree/be005c0a5c9168fa2ccebb67463dede5164136f8/research/preflight-cpc)
at `4b653752c` ran the deployed Type on a local copy before each response.
It preserved verified approvals, supplied correctly framed zero proofs
for the remaining members and required rejection at the next verifier.
The observed algorithm, key, verifier and digest had to match the plan.
Before requesting the wallet signature the complete Type had to accept.
The driver checked 152 dispatches including both modes, two reservation
sizes, partial state and extension. Two fresh deployments committed ten
transitions and refused 44 controls.

| Four-approval rotation | First trial | Repeat |
| --- | ---: | ---: |
| Five local Type checks in one session, VM cycles | 38,926,997 | 38,966,969 |
| Committed transaction including the wallet, cycles | 16,700,262 | 16,773,802 |

The [channel driver](https://github.com/CellScript-Labs/cellscript-fiber/tree/d74dba394b644723d7e6fb5d0a035298e3ac4722/research/signer-preflight)
at `97d7eacd5` blanked just the signature bytes before dispatch. It
matched the executed hash operation and digest before and after signing
for ten translated spends on two new chains. All ten malformed headers
stopped before hashing. Each chain committed a deployment, an opening
and five spends per implementation. Across both trials there were 32
node refusals and four additional dependency reorder dry runs. Both
SDK modes matched the signed operations. Each local probe cost 225,400
to 1,196,496 VM cycles.

Both drivers execute the actual programs again with the final signatures.
These probes apply to the stated policies. A different program can
branch on the seal itself. A failed probe cannot authorize a spend.

At [97d7eacd5](https://github.com/CellScript-Labs/CellScript/commit/97d7eacd5201e3518bbf7c038a28f24826556cbc)
all twenty operation reviews below reproduced the same 69 entries
and generated SDK outcomes. Two clean [iCKB exports](https://github.com/CellScript-Labs/cellscript-ickb/tree/e2013bd57c273a2f010770aa95dd2fbb5fdf6252/research/v16-candidate)
matched all 187 stable records and four individual group observations.
The historical 0.36 claim remains separate. The candidate status is
`NOT_PROVEN`.

### Reviewing the signed CPC transaction

At [8774afd8b](https://github.com/CellScript-Labs/CellScript/commit/8774afd8b3b11b3ab63a8bba7bd7d4ddbe635fd4)
the CKB adapter constructs the policy probe and standard wallet transcript.
The [Co-Build trials](https://github.com/CellScript-Labs/cellscript-cobuild/tree/2da8ab45a3d47f4ce1d0c3b2bf92f6bb9818c407/research/checked-dispatch)
checked 108 policy approvals and 44 wallet requests on two new development
chains. All 44 signed reviews matched the final Type observations, including
the ordered calls and their proof hashes. The wallet signature changed the
packed transaction while preserving the policy digest. Each trial rejected
an earlier transaction hash during signed review. The observer still has
to authenticate the loaded programs. Final admission requires all groups.

The two deployments used the same Type and verifier binaries as the
earlier driver. Ten signed transitions committed and 44 controls failed.
The independent runs with full reservations measured the following costs.

| Four approvals and a standard wallet | First trial, cycles | Repeat, cycles |
| --- | ---: | ---: |
| Five local Type checks before dispatch | 38,893,864 | 38,952,145 |
| Local Type review of the signed candidate | 14,995,761 | 15,012,139 |
| Committed transaction | 16,725,975 | 16,741,958 |

Both sets of four receipts reproduced byte for byte. At this revision,
all twenty operation reviews below reproduced 69 entries in both modes.
Each mode checked 2,425 ProofPlan records. Generated SDK tests reported
480 passes and 348 conditional skips per mode.

### Checking the executed call against the wallet request

At [4a38eb910](https://github.com/CellScript-Labs/CellScript/commit/4a38eb910dac076575e04b1492162131a95ec67a)
the checker binds each observed signing operation to a machine entry and
return location. It checks the ordered calls, concrete arguments and digest
against a request supplied by the application. The observer must authenticate
the program and supply every step of the same VM generation. The
[execution guide](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#checking-which-signing-operations-ran)
describes the limits. A blank seal can take a different branch. The following
trials repeated the check after signing and verified the actual transactions.

The [CPC trials](https://github.com/CellScript-Labs/cellscript-cobuild/tree/3ed5c5bf28bf009fc65114a5ddd62451912066cc/research/execution-review)
matched 196 Type calls on two development chains. These included 108 policy
probes, 44 checks before wallet dispatch and 44 signed reviews. The policy
request stayed available when the wallet signed its own message. The
23,600-byte Type and the external verifier matched the previous binaries.
Ten signed transitions committed and the nodes refused 44 controls.

| Rotation with full reservations and independent assurance | First trial, cycles | Repeat, cycles |
| --- | ---: | ---: |
| Five local Type checks before dispatch | 38,906,595 | 38,916,493 |
| Signed Type execution | 15,005,317 | 15,007,210 |
| Committed transaction | 16,731,290 | 16,747,491 |

The [Fiber trials](https://github.com/CellScript-Labs/cellscript-fiber/tree/41fb19f8bb5a92b7150fbf404b5d08a4b7886892/research/execution-review)
matched twenty executions to three call locations across two development
chains. The funding Lock selected raw site 0. The same commitment program
selected raw site 1 for settlement and packed site 0 for revocation.
Malformed headers stopped before hashing. The checker rejected the expected
call when no call ran. Each chain committed five original and five translated
spends and refused sixteen controls. Five translated signed Lock executions
used 7,154,790 and 7,135,226 cycles across the respective trials.

These measurements exclude host observation time. Repeated local executions
are separate from the cycles charged for a submitted transaction. Both
assurance modes reproduced all 69 operation entries across the twenty
repositories, including 2,425 ProofPlan records per mode. Each mode reported
480 SDK passes and 348 conditional skips.

### Selecting a caller after a proof changes

The [two-caller CPC policy](https://github.com/CellScript-Labs/cellscript-cobuild/tree/a80fa3d2a49e7a776e1cf233e2dcd248bf73bdf7/research/branch-review)
reads four bytes at offset 24 in the second witness. A blank proof and a
populated proof took different paths to the same digest. Both paths still
required every approval. The [adapter at f5323133c](https://github.com/CellScript-Labs/CellScript/commit/f5323133c9883b939f29c9a852b5a6f6928468fa)
requires the application to select a caller from the concrete transaction
before each execution. It checks the observed call and digest against the
selected site and policy request, including during wallet signing.

Each of two deployments recorded 22 returns to address 74188 and 76 to
74824 from entry 76984. Across both trials the adapter rejected 152 probes
that selected the other caller despite equal digests. It also rejected 44
signed reviews with missing traces and 44 with traces retained by the
observer. Separately, the nodes committed ten signed transitions and refused
44 controls. Offline replay reproduced all ten receipt files byte for byte.

| Four approvals, full reservations and independent assurance | First trial | Repeat |
| --- | ---: | ---: |
| Five local Type probes, cycles | 38,926,861 | 38,904,080 |
| Signed Type group, cycles | 14,999,014 | 14,995,562 |
| Complete signed transaction, cycles | 16,716,314 | 16,762,310 |
| Parent instructions | 62,812 | 62,825 |
| Parent stack, bytes | 17,872 | 17,872 |
| Touched parent memory, bytes | 45,056 | 45,056 |

For each fixed source, both assurance modes produced identical ELF bytes
at 4a38eb910 and f5323133c. Adding the branch to the policy increased the
Type from 23,600 to 24,424 bytes. Fresh deployments changed the outpoints
and keys. Their cycle counts cannot isolate the cost of the branch.

### Signing resolved Lock groups in session v5

At [a423151b0](https://github.com/CellScript-Labs/CellScript/commit/a423151b001d0e784f62304ff4b5f35d9afc0dd0)
the session coordinates packed Type messages and resolved Lock requests.
Each Lock request includes the ordered coverage computed from the actual
input observations. The adapter checks each accepted response again when
another writer changes the candidate.

The [CPC wallet replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/f022132ce722ed130c2d92e142f06538656663e2/research/resolved-wallet)
bound the standard wallet to its full Lock and the completed approval
witness. Two fresh deployments committed ten transitions and refused
44 controls. Both generated SDKs reproduced the wallet messages.
Local replay matched twelve files byte for byte. The two rotations used
16,704,438 and 16,743,010 cycles. Both modes preserved the guest bytes
for each of the two fixed sources.

The [ML-DSA and Falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/2554a4eb0a5ccdd17e2bd196f27c93cf58d840d4/research/resolved-session)
and [SLH-DSA](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/0974de977d0a36e550bc1dea2a37edf2e72c8136/research/resolved-session)
trials built the translated transaction before collecting proofs.
Positions 0 and 2 shared a Lock. Position 1 had an independent owner.
Replaying the two responses in either order produced identical bytes.
The return spent the rotated output. Across the original and translated
routes, the node committed 16 spends and refused 56 controls. The two
generated SDKs checked 24 requests on the eight translated spends.

The six ML-DSA and Falcon spends cost 88,395 to 190,248 cycles more
than their upstream pairs. The two SLH-DSA spends cost 2,313,723 and
156,283 cycles less. Inputs, keys and deployment identities differ across
the pairs. These measurements cannot isolate compiler overhead. The
external programs remain responsible for cryptographic verification.

At the same source path, the fresh and reconstructed requests matched
byte for byte. A different absolute source path changed the metadata,
bundle hash and session ID. Each replay required the adapter to reject
the previous response and independently verify the proof against a new
request. All other recorded fields matched.

### Reviewing an appended order before signing

The [Co-Build trials](https://github.com/CellScript-Labs/cellscript-cobuild/tree/0d9a426ccde4d8ac525ddeb53aff65730fe98a64/research/segment-approval)
used [the segment review API](https://github.com/CellScript-Labs/CellScript/commit/5db2233b4012aab382a7ce1ae3d80b4e8f4cfe30).
Adding the second input moved witness slot 1 into the input range.
Its 181 bytes stayed fixed. Both generated SDKs and the Rust checker
agreed on the changed coverage descriptor and the unchanged first
digest. The wallets repeated the review after signing. Editing the
first signature or the order count failed review even when the original
digest stayed fixed.

Two local CKB 0.207.0 deployments committed 20 spends, including four
settlements, and refused 44 controls. Each settlement used the original
Cryptape Locks and auth program. The translated Type ran earlier in the
lifecycle. These trials cover the application and SDK checks for raw OTX
witnesses. Separate adapter tests exercise signed prefix import into a
prepared WitnessArgs session.

### Selecting partial approvals for a CPC rotation

At [34bb03f4a](https://github.com/CellScript-Labs/CellScript/commit/34bb03f4a39ba3be96a76f4e9a4ac35ee07ed583)
the [Rust adapter](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#reviewing-an-extension)
recomputes a proposed import before the application selects responses.
It rejects a stale proposal, a change of network or artifact assurance
and a selection missing a required predecessor.

In the [two CPC deployments](https://github.com/CellScript-Labs/cellscript-cobuild/tree/3633bb8bd856c5b284b35f2f48993fe4e978370b/research/extension-review)
the application expanded only the fourth reservation from one byte to
96 bytes. The application approved three prior responses. The adapter
rejected the fourth response, required a fresh request and then released
the ordinary wallet request. The deterministic signature bytes repeated.
The request log distinguishes a new approval from importing the old one.

Both SDKs reconstructed 64 rotation requests across the two trials.
Each trial committed five transitions and refused 22 controls. Nine
additional host checks per trial rejected consistent changes to both
reports or omission of the new request. The 23,600-byte control and
24,424-byte branched Type matched their pinned ELF hashes in both modes.
The application still checks the entire permitted edit and the node
still executes all active Script groups.

### Restoring authorized responses

At [6829f158a](https://github.com/CellScript-Labs/CellScript/commit/6829f158a4045d6fe302a36e22180d280b538465)
the [v6 session](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#resuming-a-session)
restores an ordered checkpoint on a fresh preparation. A wallet must
keep its latest commitment independently. The trials kept it in memory
and rejected rollback in either direction. Durable wallet storage and
recovery after a storage failure remain outside this evidence.

Two [CPC deployments](https://github.com/CellScript-Labs/cellscript-cobuild/tree/45e98f2728ba95f8c71dd01269e0d3943dd7b067/research/checkpoint-review)
committed ten transitions and rejected 44 controls. Across both modes
the SDKs recomputed 136 checkpoint commitments and 316 request
commitments, including repeated approvals across snapshots. Of the
136 checkpoints, 96 were partial and 40 awaited final verification.
Changing one reservation prevented restoring the old checkpoint on
the new preparation. An explicit extension review retained three
approvals. Both policy ELF hashes remained unchanged.

The [SLH-DSA](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/cc76f1002a54dda51d2c4a54d69edac8c9bbb2dd/research/checkpoint-review)
and [ML-DSA and Falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/a99f6b337056e783da016613b748b49f6710d097/research/checkpoint-review)
trials added 24 SDK checks. Reversing two independent signers changed
the checkpoint commitment and preserved the final transaction bytes.
Across the original and translated routes, the local nodes committed
16 spends and rejected 56 controls. In all eight pairs the translated
spend used more cycles, with differences from 87,691 to 2,927,733.
The programs matched their pinned hashes. Signing checkpoints run on
the host. Different deployments, inputs and proofs affect VM costs.

### Signing a raw group head

[Session v7](https://github.com/CellScript-Labs/CellScript/commit/7ccba5e205329d34b6e612d484cc3821e41f7c92)
requires an explicit field on each writer. The ordinary SDK unlocker
keeps raw slots frozen. A [raw reservation](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#raw-witness-reservations)
requires a builder-bound direct Lock, an exclusive claim on its first
input, a complete unsigned commitment and nonoverlapping fixed intervals.
The application authenticates the writer and authorizes the layout.
The host declaration adds no bytes to the on-chain signing message.

Two [Fiber trials](https://github.com/CellScript-Labs/cellscript-fiber/tree/73123c2e2067aaf7d9c86a20b47bb68da82c67d9/research/raw-session)
checked the operation executed by each blank Lock against both prepared
sessions before requesting one signature. Funding used bytes 48 through
111, settlement used 92 through 156 and revocation used 57 through 120.
Both SDKs reconstructed the reservation hash and checked a one-byte
displacement. Both sessions preserved the prefix, rejected a changed
proof and rejected a checkpoint from the other assurance mode. Every
restored transaction matched its signed bytes and executed in the VM.

Each local node committed five original and five translated spends,
rejected eight controls per implementation and accepted two dependency
reorders in dry runs. The five translated spends used 7,156,252 and
7,207,693 cycles across the two trials. The original spends used
7,419,675 and 7,367,769. The transactions, keys and proofs vary. These
totals exclude host work and do not isolate the cost of a reservation.
The external authorization binary and both translated ELFs matched their
pins. The policy selects a single fixed tail on each of three layouts.

The [CPC replay](https://github.com/CellScript-Labs/cellscript-cobuild/tree/5941214ad869d6e4dd9be0175f9590b4834340d4/research/explicit-fields)
kept the ordinary Lock route. The two historical extension records
required a field on every seal. The updated SDK comparison rejected
both an absent field and a raw declaration on the standard wallet.
Fresh sessions matched the recorded packed candidates at 136
checkpoints across ten transitions. These are offline comparisons
against the two earlier deployments. No v6 session was imported.

### Reconstructing policy approvals in the wallet

The [wallet study](https://github.com/CellScript-Labs/cellscript-cobuild/tree/c76e8a25bd52e74616f405ffc6517e02f140089a/research/policy-sdk)
used [8c3d4cfb0](https://github.com/CellScript-Labs/CellScript/commit/8c3d4cfb0c8118d7bff91e79ebd5ba64617dfc30)
on two new local CKB deployments. Each committed five transitions.
Each node rejected 21 Type controls and one stale wallet signature.
Rotating both keys consumed 16,750,485 and 16,749,124 cycles for the
complete transactions. The two transactions used different OutPoints
and proofs. The wallet review runs off chain.

In each ELF assurance mode the generated SDK matched the Rust approval
order, signing descriptor, CPC digest, rotation context and standard
wallet digest for all ten signed transactions. It checked 22 approval
ranges and 20 unsigned proposals and rejected 128 malformed reviews.
Compact and maximum-width reservations produced the same policy
commitments. A proof byte change altered the standard wallet message
and preserved the CPC digest. A network change altered the rotation
context and preserved the digest.

The [review API](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#reviewing-cpc-transitions-in-a-generated-wallet)
requires trusted live inputs, a pinned Type and an application decoder.
It reconstructs the required approvals. Separate verifier execution
establishes whether the supplied signatures satisfy them.

## Feedback register

| Observation | Reproduction and disposition |
| --- | --- |
| PC-relative constant reads, high | At a5c6ac439, compiling the [iCKB Logic entry](https://github.com/CellScript-Labs/cellscript-ickb/blob/b6cba6018e5290660dbe2d13edef7608f7fb1cef/src/logic.cell) rejected its 32-byte Script code hash with V2420. Collapsing far branches shifted the logical address by 48 bytes. The checker now evaluates AUIPC with the physical instruction address. The original read-only bounds remain in force. Run `cargo test --locked -p cellscript --test artifact_checker memory_hashes` for the accepted VM paths and the two one-byte extent changes. |
| Loop-built vectors, high | [Minimal prefix](https://github.com/CellScript-Labs/cellscript-cobuild/blob/ddc41ca18eb532e9754eb542b9c1e4cea9cbed7a/research/signing-stages/dynamic-prefix.cell) at 94d1d21b4 failed V2420. A loop join lost the exact scalar write address. The backend emits lower and upper address checks for scalar pushes in functions with control-flow joins. The independent lifetime checker remains unchanged. Run `cargo test --locked -p cellscript --test structured_vectors` for the full 256-byte prefix, 32 spans and first excess element at each scalar width. |
| Explicit default domain cost, medium | [Matched probes](https://github.com/CellScript-Labs/cellscript-cobuild/blob/e5932c83ad684b2ae5feee1f0eb87646b1762d3f/research/signing-transcript/measurements.json) at 99f05c375 show 995 more fixture cycles and 1,112 extra ELF bytes in every one of 62 default-domain cases. At 871f2c9e5 the Type executes 369 more instructions and uses 272 additional stack bytes. The cycle delta comprises 717 instruction cycles and 278 scheduling and loading cycles with unchanged synchronous syscall costs. At 202614e86 the measured difference falls to zero. The optimization requires the private literal shape described above. |
| Browser transcript fixture, resolved | At 202614e86 the test still supplied a numeric domain ID. Both current domain bindings must be rejected by the metadata-only summary. Run `cargo test --locked -p cellscript-wasm --features wasm` for all 36 browser tests. |
| Browser build, blocking | At 731a4af52 the deployment metadata path needed a failure identity conversion compiled only for native targets. The first change shares the conversion. The second updates a stale selector fixture and requires the removed vector constructor to produce the current diagnostic. Run `cargo test --locked -p cellscript-wasm --features wasm`. All 36 tests passed. |
| Generated SDK multi-block hashing, resolved before push | Split updates exposed two incorrect message permutation rows during development. The corrected SDK matches the independent vectors. Run `cargo test --locked -p cellscript --test cli personalized -- --test-threads=1` with Node 22. |
| Historical iCKB matrix at 5f47d0dbf | Run `cargo test --locked -p cellscript --test ickb_diff -- --test-threads=1` at that pin. 51 passed, 173 failed, one ignored. All 173 pairs of expected and measured execution values remained unchanged through 202614e86. A separate export at that pin reproduced 37 accepts and 150 refusals across 187 pairs. The historical archive and strict assertions remain intact. |

## Signing responsibilities across twenty projects

Each link pins the implementation that supplied the classification.
The signing paths below describe the original inventory. The separate
authoring-v16 studies repeated private node transactions across all
twenty projects at edd3b139e. Those runs used historical drivers where
needed. The third column links the subsequent Developer and Architect checks
at [48f9aa41b](https://github.com/CellScript-Labs/CellScript/commit/48f9aa41b4bc4b1dbbd1d187670de4ecdfa0081f).
Each independent repository pins its source, compiler and signed fixtures.
The two modes reproduce the same bytes for admitted transactions.
Some rows deliberately test transactions rejected by the node or
outside native admission. A checked projection alone says nothing
about an external verifier's internal behavior.

The last column pins two builds per repository at 4b653752c.
Both builds repeated the counts above and matched e4e1b0984 on
guest bytes. Compared with the initial v16 migration, 62 guests kept
their exact bytes, six shrank and one changed at the same size.
The eight hash operations include two diagnostic copies and a Cells
account commitment that confers no signing authority.

At 34bb03f4a all 20 pairs of `research/authoring-v16` and
`research/operation-review` Git trees matched the pins in the final
column. Running each `research/operation-review/verify.mjs` with that
native compiler, Node 22.23.2, npm 10.9.8 and TypeScript 5.9.3 matched
all 69 recorded entries. Each assurance mode covered 2,425 ProofPlan
rows and passed 480 generated SDK tests with 348 conditional skips.
The operation review checks builds, artifact identity and SDK tests.
Fresh node evidence is reported separately for each deployment.

| Project | Required signing and verification boundary | Both SDK modes at 48f9aa41b | Operation review at 4b653752c |
| --- | --- | --- | --- |
| [Bitcoin SPV](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/blob/2d7037d79d5d94bcee631fb5fca95273b4dbb894/docs/SIGNED_NODE.md) | A wallet covers the input group and proof or update in output_type. Bitcoin proof verification remains separate. | [de254e480](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/tree/de254e4804843429af3720defc0c2738e54816ac/research/dual-sdk) Seven creation, update, reorganization, reset and destruction cases across two header sequences. | [213a5f788](https://github.com/CellScript-Labs/cellscript-bitcoin-spv/tree/213a5f788133258b73ce1e15c7be669191260dae/research/operation-review) |
| [Cells Contracts](https://github.com/CellScript-Labs/cellscript-cells-contracts/blob/92d5bbce728dfcca05aac91dab42a4d30dc044b3/docs/SIGNED.md) | The secp group signs registration and namespace activity. Type IDs, relative time and listing rules require application checks. | [de4b368d4](https://github.com/CellScript-Labs/cellscript-cells-contracts/tree/de4b368d439c7a346d585b73b967e76dea2c50b5/research/dual-sdk) Seven post-deployment transactions and two additional purchase projections with Type ID admission. | [8b7f6cd37](https://github.com/CellScript-Labs/cellscript-cells-contracts/tree/8b7f6cd3739b9bbe348ae59338c86af4a59c3ff6/research/operation-review) |
| [Co-Build](https://github.com/CellScript-Labs/cellscript-cobuild/blob/e5932c83ad684b2ae5feee1f0eb87646b1762d3f/research/signing-transcript/README.md) | Ordinary and OTX preimages have distinct framing and coverage. A new standard wallet signs the extra and CSPOL in the receipt study. The original demonstration Locks remain external. | [f9b604094](https://github.com/CellScript-Labs/cellscript-cobuild/tree/f9b6040940b2febf031d8501fad39e21474c116c/research/dual-sdk) Two fresh CPC deployments, ten transitions and 32 controls under signing session v3. | [8575b40e7](https://github.com/CellScript-Labs/cellscript-cobuild/tree/8575b40e79312fba39f09e72ff462fb8f9877957/research/operation-review) |
| [Combine Lock](https://github.com/CellScript-Labs/cellscript-combine-lock/blob/2b64173fe95381df3b321cf68bba132cff7d80ad/docs/SIGNED.md) | The example child zeros a nested 65-byte seal and checks a committed configuration. Keep child dispatch and its authentication program. | [88cb5d710](https://github.com/CellScript-Labs/cellscript-combine-lock/tree/88cb5d710af69d1fd9054bfa35e2043e38aebfe6/research/dual-sdk) Native and mixed transactions. The original port alone has no native artifact. | [8f9afac7c](https://github.com/CellScript-Labs/cellscript-combine-lock/tree/8f9afac7c13cf3a8d14f2075352329abd012695e/research/operation-review) |
| [DID Contracts](https://github.com/CellScript-Labs/cellscript-did-contracts/blob/3255bcb5ebbb2f23f256f0347e7228682a7f603a/docs/SIGNED.md) | An ordinary wallet authorizes updates. The DID Type and Type ID bind the application state. | [ae65030f1](https://github.com/CellScript-Labs/cellscript-did-contracts/tree/ae65030f1592a8be427bbca055f0b7e4393f9508/research/dual-sdk) Application and refund under the registration entry. | [81b115bcd](https://github.com/CellScript-Labs/cellscript-did-contracts/tree/81b115bcda507da9ba8111be8ecdd8159c528650/research/operation-review) |
| [Fiber](https://github.com/CellScript-Labs/cellscript-fiber/blob/d4c62e882d9a5c3063cc7ab8869f3eeeb8013b60/docs/SIGNED_NODE.md) | Funding excludes CellDeps. Revocation uses output data, argument bytes and a big-endian version. Individual and aggregate signatures require distinct verification. | [315b7e6fe](https://github.com/CellScript-Labs/cellscript-fiber/tree/315b7e6fe83a7135265e34ec4535269e7d6a2876/research/dual-sdk) Five committed transactions and one dependency reorder checked by dry run. | [c5f9fe83d](https://github.com/CellScript-Labs/cellscript-fiber/tree/c5f9fe83d3e34b401ead30779dd8fb031fa4de48/research/operation-review) |
| [Force Bridge ETH](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/blob/536ce94fe95c0f9882987787e0fee2773763099f/docs/METHOD.md) | An owner Lock covers management. The bridge checks an Ethereum proof with the original external verifier. | [595004797](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/595004797cf9fb3946f8e5628ad5d75ee9fc6d69/research/dual-sdk) Seven native and seven mixed transactions. The original-only series remains external. | [7a1d271f7](https://github.com/CellScript-Labs/cellscript-force-bridge-eth/tree/7a1d271f77882626b7a6b845ee737478604e04c2/research/operation-review) |
| [iCKB](https://github.com/CellScript-Labs/cellscript-ickb/blob/b6cba6018e5290660dbe2d13edef7608f7fb1cef/docs/SIGNED_LOGIC.md) | Wallet groups cover orders and DAO operations. Issuer identity, DAO maturity and xUDT authorization remain independent. | [d5c28956a](https://github.com/CellScript-Labs/cellscript-ickb/tree/d5c28956af0285b94abe01c6c8804595eb57a092/research/dual-sdk) Two signed Data2 deployments, each with a deposit, conversion and withdrawal request. Data1 and external-only controls remain refused. | [0a0f9e35d](https://github.com/CellScript-Labs/cellscript-ickb/tree/0a0f9e35d46b63ed727b1241afdd57555a4194ea/research/operation-review) |
| [ML-DSA and Falcon](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/blob/7fbf0acceacda539ebfa859c73babf232fa3fa68/docs/SIGNED_NODE.md) | MessageAll includes framed resolved inputs and group-specific fields. Preserve empty versus absent options and the selected external verifier. | [5b46d80a0](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/5b46d80a008030e69049b2d00aa2622fae1a556a/research/dual-sdk) Six rotations and returns, eight checked policy programs and their pinned external verifiers. | [1ac170bce](https://github.com/CellScript-Labs/cellscript-mldsa-falcon/tree/1ac170bce39514865059056985cf9acef5b7528d/research/operation-review) |
| [Nervina DEX](https://github.com/CellScript-Labs/cellscript-nervina-dex/blob/17ed4bb214600a721d0b74e8046444570d7a9f3e/docs/SIGNED_NODE.md) | Wallet signatures cover order creation, payment or cancellation. Order fulfillment also checks settlement without a seller signature. | [e4ea13719](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/e4ea13719e79827ec348e6df40ff6a5b48f0d57f/research/dual-sdk) Six rows covering mixed settlement and two additional currencies. | [8ae681b20](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/8ae681b2020bd88a81db93f938a6be355a328446/research/operation-review) |
| [NFT Scripts](https://github.com/CellScript-Labs/cellscript-nft-scripts/blob/b3edb3b5918eef62de9bc504672ad33a0995eaa7/docs/SIGNED.md) | Issuer and owner wallets sign different lifecycle steps. The signed rejection controls still require Type validation. | [bd33380e6](https://github.com/CellScript-Labs/cellscript-nft-scripts/tree/bd33380e65627ed543ac6197f1259ffea0f607a6/research/dual-sdk) Five committed transactions and a reconstructed mint that failed with exit 14. | [41683330b](https://github.com/CellScript-Labs/cellscript-nft-scripts/tree/41683330b535d29596b17bfe8e122ba910733e42/research/operation-review) |
| [Nostr Binding](https://github.com/CellScript-Labs/cellscript-nostr-binding/blob/a4ae145bdad50fe2263b7011cea9c19c2850a547/docs/SIGNED.md) | BIP340 signs event IDs. The Lock event includes the CKB digest and follows output event construction. JSON byte identity matters. | [6b85abdf6](https://github.com/CellScript-Labs/cellscript-nostr-binding/tree/6b85abdf6ed8660acb7350a3771dc88f64bbc06f/research/dual-sdk) Nine mint, transfer and burn cases in three configurations with translated groups. | [d0ff5f6f8](https://github.com/CellScript-Labs/cellscript-nostr-binding/tree/d0ff5f6f846f76b173b114fab25069c1f18cc8d1/research/operation-review) |
| [Perun](https://github.com/CellScript-Labs/cellscript-perun/blob/2c1332a4526f9d4f64eb37ea3ea57a98e5b825c3/docs/SIGNED_NODE.md) | The wallet and the original Channel Type verify different commitments. Transaction-level digest coverage excludes participant state signatures. | [c01cf048f](https://github.com/CellScript-Labs/cellscript-perun/tree/c01cf048fe06b4ec77de02634b17b0551353b771/research/dual-sdk) Three close attempts, including two node refusals. The Channel Type remains external. | [c3a70f546](https://github.com/CellScript-Labs/cellscript-perun/tree/c3a70f546c34f19096d41024d76a90be19673438/research/operation-review) |
| [Proxy Locks](https://github.com/CellScript-Labs/cellscript-proxy-locks/blob/4363f27d9ad9803320ebbebeed812f0755071167/docs/SIGNED.md) | The translated controls rely on other groups. An independent secp Lock signs the transaction. | [344c90e50](https://github.com/CellScript-Labs/cellscript-proxy-locks/tree/344c90e5026157542b26ffa3e625fb065426139b/research/dual-sdk) Two creation and spend pairs with native groups. The original-only pair retains the empty artifact refusal. | [68590b31a](https://github.com/CellScript-Labs/cellscript-proxy-locks/tree/68590b31a550effba5fc3ec33eea30c35a0f011e/research/operation-review) |
| [SLH-DSA](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/blob/2850a8ade268af3e1a48cb8e4ae4bbba9ed0d040/docs/SIGNED_NODE.md) | Separate MessageAll from the policy commitment. Keep the original verification algorithm and large witnesses. | [b251ec0e6](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/b251ec0e6b47ef970a255df58ce76f1e177a1b3e/research/dual-sdk) Rotation and return with original external SLH-DSA verification. | [433b785fe](https://github.com/CellScript-Labs/cellscript-quantum-resistant-lock/tree/433b785fe785f4add06e4872f9afe0e519f3bb95/research/operation-review) |
| [RGB++](https://github.com/CellScript-Labs/cellscript-rgbpp/blob/cc1e2e89e7e915d546fbaa186c431d5e7401d2b7/docs/SIGNED_NODE.md) | Sponsor and recipient wallet messages differ. Bitcoin time and release proof checks belong to the external protocol. | [8968d59f4](https://github.com/CellScript-Labs/cellscript-rgbpp/tree/8968d59f43b328ffc933e33876fa0bc5afb66919/research/dual-sdk) Two signed BTC Time and RGB++ transactions using upstream fixture data. | [bc7f0f2ba](https://github.com/CellScript-Labs/cellscript-rgbpp/tree/bc7f0f2ba6e14bd0692ff447388af4286ac1644d/research/operation-review) |
| [Session Kit](https://github.com/CellScript-Labs/cellscript-session-kit/blob/e80427bcad46dcb7eec312311077d1a578a7935e/docs/VERIFICATION.md) | The session Lock checks owner, delegation and deadline conditions. A separate wallet signs. No session signature is consumed. | [22d4175e6](https://github.com/CellScript-Labs/cellscript-session-kit/tree/22d4175e6e7f4594ef8e7278f0c3d3c44e1faffe/research/dual-sdk) Five transactions with active native groups and seven controls outside native admission. | [85ce55a75](https://github.com/CellScript-Labs/cellscript-session-kit/tree/85ce55a756278d3464e551f193c94264554c491c/research/operation-review) |
| [Spore](https://github.com/CellScript-Labs/cellscript-spore/blob/1331c2f3499f65299a60c92286ba21a1c2b760ab/docs/SIGNED_NODE.md) | An ordinary wallet covers the extra action bytes. Keep the seal-first layout distinct from message-first Co-Build. | [e418fae6a](https://github.com/CellScript-Labs/cellscript-spore/tree/e418fae6a077a73154ae00418cbdf34a7555f233/research/source-coordinate) Transfer, burn and a misplaced witness control under the one-word source coordinate ABI. | [ac3640988](https://github.com/CellScript-Labs/cellscript-spore/tree/ac364098869b3910e1fe0d322f4f52379fe9b8ba/research/operation-review) |
| [Time Scripts](https://github.com/CellScript-Labs/cellscript-time-scripts/blob/daf3d0c35473ddfdff2e986f44f8e4dd81f754f3/docs/SIGNED.md) | Wallet coverage includes the extra and, on update, an empty group continuation. Time and successor checks remain with the Types. | [59c7207bc](https://github.com/CellScript-Labs/cellscript-time-scripts/tree/59c7207bc7032139351f36c67851e484c585686c/research/dual-sdk) Creation and update with both native scripts and both individual substitutions. | [39168095f](https://github.com/CellScript-Labs/cellscript-time-scripts/tree/39168095fd4b5a352493a819e43b7875d91efd6a/research/operation-review) |
| [Unique Cell](https://github.com/CellScript-Labs/cellscript-unique-cell/blob/afde0a14d901460d745f4a1d554b1aac26eb00b1/docs/SIGNED.md) | A standard secp wallet signs creation. The Type enforces its first-input identity separately. | [7f71e7218](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/7f71e7218b39ac37b60f23dc8ff2abd45e173a1f/research/dual-sdk) Native and mixed identity checks with the checked byte module in the frozen package. | [4f360af39](https://github.com/CellScript-Labs/cellscript-unique-cell/tree/4f360af39341cd1a60f0db8aab28a12f2823feab/research/operation-review) |

## Signing schedule controls

The [session v9 cases](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/schedule.rs)
cover the direct message limit, repeated framed reads, mandatory shrink,
checkpoint replay and explicit ordering. The [Lock cases](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/resolved.rs)
cover a fixed seal displaced into a selected range and a range that would
extend beyond the shortest allowed witness. The [proof cases](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/proof.rs)
check which writers become visible after selection. Earlier execution
records do not establish these results.

The [parallel cases](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/parallel.rs)
compare partial and complete seal positions when one writer shrinks by
16 bytes and another grows by 48. A later placeholder must move by 32.
The resolved cases include a signed tail moving across a resized head.
The [raw cases](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/raw.rs)
preserve gaps and neighboring bytes. The [generated wallet controls](../../../tests/cli/cpc_review.mjs)
exercise a framed proof, both arrival orders and an all-zero test response
with an unchanged candidate hash. These comparisons passed. After a
reservation grows from one byte to seven, signing produces the same
transaction as before resizing. The final placement still records the
seven-byte reservation of the new proposal.

## Remaining acceptance work

Verify resolution and ordered reads inside the guest for the legacy
profiles outside the [Co-Build and standard Lock cases](#ordered-co-build-and-standard-lock-reads)
and the [post-quantum cases](#ordered-post-quantum-verifier-reads).
Extend the observed branch and bounded iteration checks
to the remaining production candidates. Extend the checked builder binding to the remaining
signer policies. The conditional VM and [node cases](#conditional-signing-on-local-nodes)
cover a choice of proof keys and a [choice within one key](#one-proof-key-and-two-approvers).
Both select one of two preauthorized routes. Other policies that change the message or
required authorities based on proof bytes still need separate execution
review. The two-caller trial held both fixed.
The [proof-dependent host coordinator](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#proof-dependent-signing)
adds a single decision over preauthorized plans. Its host ECDSA controls
passed. The deployed CPC policy has its own acceptance record below.
The separate [conditional Type fixtures](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#reviewing-the-common-request)
target two proof keys, first-request controls, a fixed BIP340 policy
and an ECDSA approval between BIP340 slots. They include independent
message reconstruction, verifier argument and process exit checks, checkpoint replay
after resizing and final wallet coverage. The
[conditional extension cases](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#extending-a-proof-dependent-session)
exercise policy changes, shifted seal reads and a same-width wallet
edit on both builder paths. They require a fresh wallet signature,
replay of the selected policy and complete transaction verification.
All three fixtures carry the original preflight into each later Type review.
They challenge a different first key, a later signing site, a different
algorithm, a probe-only decision and reuse across preparations.
The [finalization cases](../../CELLSCRIPT_SIGNING_TRANSCRIPT.md#final-transaction-and-receipt)
compare application receipts across checkpoint recovery, import, both
arrival orders and bounded length changes. The host dry-run fixture uses
a synthetic response. It requires rejection of an altered group, chain,
fee or assurance before contacting the node. Further synthetic controls
change the connected network between stages, the fee returned by the
pool, the submitted hash and the body of a committed transaction. The
last case keeps the raw hash and the length of each witness unchanged.
The Type fixtures compare
the receipt with the signed VM observation and the actual packed ranges.
The [recovery controls](../../../crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/raw/recovery.rs)
use synthetic admission and inclusion responses. They cover a changed
preparation, failed persistence, a lost reply, a second attempted send,
same-hash witness substitution, a changed inclusion and an unchanged raw
SDK slot. The synthetic cases passed. The [Finance node trials](../../CELLSCRIPT_FINANCE_RESOURCES.md#authoring-v17-replay)
covered the complete and operations paths in both assurance modes.

The [Co-Build recorder and independent comparison](https://github.com/CellScript-Labs/cellscript-cobuild/tree/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17)
pin compiler `1cc0aca7`. They target the original CPC Type, two assurance
modes, compact and full placeholders, and the extended rotation. Each
deployment must account for 22 signed layouts. The comparison separates
the ECDSA length prefix from the bytes delivered to its verifier.
For each preflight and signed run, the [process observer](https://github.com/CellScript-Labs/cellscript-cobuild/blob/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17/status.rs)
matches the resolved program, caller argument strings, loader inputs,
SPAWN process ID and WAIT result against the child events. The
[SDK comparison](https://github.com/CellScript-Labs/cellscript-cobuild/blob/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17/status.mjs)
recomputes the four inputs from the candidate and policy. Both SDKs
select the Lock of physical witness one within a 408-byte maximum.
The CKB reader and the independent table decoder check the selection
and the proof positions within the packed transaction. Each rejected
preflight must stop after the first rejected proof. The comparison
distinguishes the child exit 1, the protocol exit 48 and the separate
SDK controls for transport failure.
The wallet comparison reconstructs every partial candidate in checkpoint
order and compares the ready set, message sizes and writer dependencies
against the v9 schedule. In dispatch order it separately compares the
generated TypeScript view to Rust at 98 signing stages and two reservation
changes per deployment. It rebuilds those packed candidates from the
original fields, the relevant placeholder widths and the final seals.
Each comparison checks the original and current packed positions, current
field offsets, encoded sizes and commitments of all received proofs.
Only the fixture's deterministic fourth proof can be reconstructed this
way across reissue. The native session ID stays local.
The same responses enter a second session as
one batch in descending policy order. A stale request, early wallet,
repeated writer or changed last signature must preserve the initial
checkpoint. After successful replay the restored candidate must produce
the same wallet request, signed bytes and receipt as sequential signing.
The node driver used the restored result for each submission.

The [out-of-order comparison](https://github.com/CellScript-Labs/cellscript-cobuild/blob/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17/out_of_order.rs)
also withholds each approval that precedes another received response.
The 22 layouts give 30 additional probes per deployment. After restart
from each checkpoint the selector receives all the actual later proofs.
Only the missing payload receives zeros at maximum width. The SDK
must observe the prefix through that rejection, preserve the checkpoint
and produce the same wallet request after the final reply. A separate
table encoder reconstructs the private probe and the candidate. The
comparisons passed on both deployments and in the offline replay.

The [generated wallet](https://github.com/CellScript-Labs/cellscript-cobuild/blob/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17/schedule.patch)
must also reproduce each policy probe from the original proposal and
the accepted responses. The 54 ordinary dispatches include reissue
after rotation. A further 30 previews exercise delayed replies. Compare
the pending request to the original wallet request for that policy member.
Compare the candidate and probe commitments and every proof range to
the independent encoder. Match the private bytes to the transaction
actually observed in the Type. Preview provides no execution evidence
by itself.

The [fresh local driver](https://github.com/CellScript-Labs/cellscript-cobuild/blob/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17/node.rs)
requires an aggregate estimate and a pool response for every layout.
Only the independent full reservation advances to submission for each
of the five operations. The adapter must observe the same inclusion and
transaction index as the original driver, which also checks the witnesses,
live outputs and consumed inputs.

The [CPC recovery driver](https://github.com/CellScript-Labs/cellscript-cobuild/blob/612225ad26b308a9763f026ab1078b03a11b2723/research/verifier-exits-v17/restart.rs)
persists both packed transactions and the v2 signing identity before
submission. After confirmation it reopens the files in the same process.
The observer must reject the original placeholders under the same raw
hash and then match the signed transaction, inclusion, tip and depth of
the normal client. The disposable node mines no blocks between clients.
Offline replay recomputes the archived identity commitment and compares
both transaction hashes with the rebuilt bytes. It cannot refresh node
evidence or establish recovery after a process crash.

Repeat the assurance checks whenever a deployment's executable changes.
Full backend acceptance and ABI approval remain open.
