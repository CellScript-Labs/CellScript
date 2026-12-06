# DeFi foundation remediation ledger

The feature baseline is `a5cde47c3`. The pinned CKB source revision is
`f7fa4436737756f97a24e254f22c13a36316ecea`. This work retains the split
settlement as a control and suspends new DeFi features. The original
implementation observations, signed execution cases and workarounds are in the
[roadmap implementation record](DEFI_ROADMAP_IMPLEMENTATION.md).

## Open engineering work

| Issue | Reproduction and affected boundary | Evidence or next acceptance criterion |
| --- | --- | --- |
| [#119](https://github.com/CellScript-Labs/CellScript/issues/119) | Unified settlement reached V2400 with a 4,918,820-byte lowering record. Repeated result frame inventories and machine edges account for most of the measured reduction. | `73fda22ba` compacts the same verified record to 4,003,748 bytes. The historical and rebuilt ELF hashes agree. [Architecture, measurements and remaining alternatives](ARTIFACT_ASSURANCE_ARCHITECTURE.md) |
| [#120](https://github.com/CellScript-Labs/CellScript/issues/120) | Tagged fixed-group policy rejects an aggregate or wide helper call with E2101 while an ordinary entry passes. | Preserve individual argument widths, backing storage and exact tagged witness bytes. Exercise both dispatch paths and independently reject substituted arguments. |
| [#121](https://github.com/CellScript-Labs/CellScript/issues/121) | Payload enums of 17, 33 and 66 bytes and a record wrapping a wide result expose E2102 and the direct-result boundary. | Bind canonical tags, active payload and caller-owned storage in a general fixed sum ABI. Compare with the flat result flag workaround. |
| [#122](https://github.com/CellScript-Labs/CellScript/issues/122) | An inlined fixed private order record loses field availability inside a loop. The helper rereads the fields from a typed receipt. | Preserve field origin and initialization across the join and invalidate partial writes and aliases. Cover wide and Boolean fields together. |
| [#123](https://github.com/CellScript-Labs/CellScript/issues/123) | Public `InputView<PoolState>` reaches V2419 during frozen interface projection. | Carry schema and source-bound loans across public package boundaries. Check exact ownership and layout before accepting a linked call. |
| [#124](https://github.com/CellScript-Labs/CellScript/issues/124) | An exact 32-byte raw witness read uses an offset derived from the outer Molecule length. | Bind exact field-relative read width and extent to the same typed field, including nonfinal fields and all supported witness owners. |
| [#125](https://github.com/CellScript-Labs/CellScript/issues/125) | Fixed-size enum reserves a 449-byte proof slot even in its empty alternative. The bounded list probe fails general length/index use. | Canonical short, empty and max-count witness encoding, independently checked element access and codec parity. |
| [#126](https://github.com/CellScript-Labs/CellScript/issues/126) | A 4,264-byte entry witness fails at runtime with error 25 under the outer 4,096-byte cap. Trailing witnesses retain their separate contract. | Report payload and Molecule envelope lengths before signing. Keep the two size and signature domains separate. |
| [#127](https://github.com/CellScript-Labs/CellScript/issues/127) | A signed native asset settlement or position transfer uses one custom Type with ordinary wallet Locks. The bundle materializer rejects one authored group. | One direct authored group now passes the same Script, role, code CellDep and commitment checks as multiple groups. An empty bundle or a standalone spawned participant is rejected. |
| [#128](https://github.com/CellScript-Labs/CellScript/issues/128) | Raw index passed across a package boundary and used as a Cell selector produces E1016. | Preserve the source-selector type contract and diagnose the specific missing global/group owner. |
| [#129](https://github.com/CellScript-Labs/CellScript/issues/129) | A 536-byte fixed Cell view exceeds its 512-byte limit, and the current fixture flattens part of its key. | Admit narrow reads against a checked larger/nested layout while keeping the materialization cap. |
| [#130](https://github.com/CellScript-Labs/CellScript/issues/130) | The raw `input_since_at` warning suggests an unavailable projection for an untyped Cell selector. | Test the recommended accessor for exact packed CellInput across global and group coordinates, including Cells without a Type. |
| [#131](https://github.com/CellScript-Labs/CellScript/issues/131) | A local fixed-array store requires a constant index. The application uses a streaming fold. | Validate element extent and assignment through variable-index stores, initialization and bounds and failure order. Keep streaming as its own baseline. |
| [#132](https://github.com/CellScript-Labs/CellScript/issues/132) | Entry decoding materializes complete witness bytes for callers using a subset. | Measure copies, syscalls, witness bytes and observed stack use. Independently validate sparse reads without changing the witness envelope contract. |
| [#133](https://github.com/CellScript-Labs/CellScript/issues/133) | Consumers need verified result bytes produced by a separate Script group in the same transaction. | Require concrete group execution, exact code and operation identity and bound effect permissions. Keep child invocation and advisory compatibility in their existing workstreams. |
| [#134](https://github.com/CellScript-Labs/CellScript/issues/134) | A stale bundled root digest raised UPG3001. Explicit repinning corrected the fixture. | Report the stale source and affected build units deterministically without writes under frozen or check operations. |
| [#135](https://github.com/CellScript-Labs/CellScript/issues/135) | A known-zero and a nonzero fixed Hash binding both retain a 65,640-byte executable, 2,023 lowering blocks and 79 syscall sites. | Prove the closed result propagation and preserve the first observable failure, with both known and unknown bindings. |
| [#136](https://github.com/CellScript-Labs/CellScript/issues/136) | A fresh clone could not fetch the pinned DOB object `d4fbb963e64d5810bf132a2bed6cb56cbf8217bf`. | The remote again refused the exact object. Restore reachability of the pin or review an equivalent replacement. |
| [#137](https://github.com/CellScript-Labs/CellScript/issues/137) | Historical pool and LP replay retain handwritten offsets after live discovery adopted the fixed Cell codec. | Rebuild snapshots using schema-bound codecs with exact layout identity and historical replay and reorg parity. |
| [#138](https://github.com/CellScript-Labs/CellScript/issues/138) | Ordinary ELF compilation previously built the complete lowering and source-map evidence. | Two build modes produce identical executable bytes. Ordinary builds, SDK generation and scenarios can run without the sidecars. Finish migration of the remaining explicit and compatibility entry points before changing strict defaults. |
| [#139](https://github.com/CellScript-Labs/CellScript/issues/139) | Formal ProtocolBundle uses an independent artifact report and verified bundle ID for every selected artifact. | Ordinary admission compares the ELF and metadata with a frozen local build, issues its own report and checks live Script dependencies before signing. Exact and open handles still require independent verification. |
| [#140](https://github.com/CellScript-Labs/CellScript/issues/140) | Publication, code origin and certification consume exact verified bundle evidence. | Registry source-package publication and rebuilds use ordinary compilation. Artifact and certification policy continue to check the evidence floor they declare. Deploy planning binds the executable and target without minting an independent verification receipt. |
| [#141](https://github.com/CellScript-Labs/CellScript/issues/141) | The pinned NovaSeal parent Lock reaches E2400/V2420 at `runtime:__ckb_pipe` under both the archived and current independent compiler paths. | Prove IPC memory effects within the nested-view lifetime analysis, including exact write footprints, protected regions and failure cases. The release gate continues to require independent evidence. |

## Repairs already in the roadmap baseline

| Commit | Defect and retained evidence |
| --- | --- |
| `62efe1ace` | Expected `i32` context was lost under unary decimal minus. Independently checked execution covers endpoints and width rejection. |
| `3bc66b75b`, `966d9d55b`, `3927cd217` | Checked unsigned and signed conversions and simulator callable-tail evaluation. The roadmap retains model, VM and checker mutation results. |
| `a6a0da43e` | Explicit file formatting rewrote 25 siblings. File selectors now operate on the selected source. |
| `fbd6c978c` | Scenario source discovery treated package-linked fixtures as standalone programs. Moved the fixtures to their owning integration harness. |
| `56b21ada2` | SDK build identity diagnostics and named fixed Cell decoding. Generated encoder now copies caller-owned Buffer fields. |
| `20d628106` | Corrected the stale bundled package graph source lock. The follow-up tooling gap remains #134. |
| `bdc53cbd1` | Named constants in bounded witness constructors now use the same checked lowering as literals. |
| `4c2013523` | Codegen wrote a zero high limb for widened unsigned values, while admission treated eight bytes as initialized. The regression binds full destination initialization and rejects a forged high limb. |
| `4673069bd` | Mixing paired and packed raw hashes triggered V2420. The fixed 64-byte preimage uses the existing checked raw hash path. |
| `a22dcd192` | Parallel fixtures reused a transaction hash as an evidence directory across different compilation contexts. Isolated namespaces retain ordinary parallel execution. |
| `61df565ee` | Contextual lifecycle keywords could not be referenced as expressions before punctuation. Fixed expression lookahead while preserving lifecycle statement parsing. |

## Acceptance boundary

Ordinary compilation coverage records 15 executables and 7 library packages
under `examples/finance`, with zero lowering records in that lane. The pinned
CKB split settlement runs matched all seven ELF hashes and all 44 signed
transactions across assurance modes. The recovered unified verifier passes
independent admission. The split settlement supplies the signed comparison
because the archived unified source has a different transaction and witness
shape. Keep feature work paused until the integration gates and outstanding
application workarounds have been reviewed.
