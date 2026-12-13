# Packed transaction signing transcripts

The first native profile in [#145](https://github.com/CellScript-Labs/CellScript/issues/145)
is `cellscript-packed-transaction-blake2b-256-v1`. It computes a digest.
The application still has to check the signer, policy, replay context and
coverage of every business input. A digest comparison against a value supplied
by the same caller provides no authorization on its own.

## Byte contract

```cell
module native_message;
action verify(witness expected: Hash) -> u64 {
    let offsets: Vec<u64> = [];
    let sizes: Vec<u64> = [];
    let prefix: Vec<u8> = [97];
    let suffix: Vec<u8> = [98, 99];
    let domain: Vec<u8> = [99, 107, 98, 45, 116, 99, 111, 98, 45, 115, 105, 103, 104, 97, 115, 104];
    let digest = ckb::transaction_blake2b_personalized(offsets, sizes, prefix, suffix, domain);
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
3. Use at most 32 offset and length pairs. Each local byte string other than
   the domain is limited to 256 bytes. Counts must match. An empty range may
   begin at the end of the transaction. Invalid ranges, arithmetic overflow,
   unavailable data and oversize vectors fail closed.

## Review and replay

The compiler records typed local IDs for the five operands and result at
each entry, block and operation. The independent checker reconstructs the
sites, checks runtime access attribution and checks the streaming machine
contract including personalization padding and initialization. ProofPlan
reports the runtime operation. Neither review can infer the intended scope
of a signature from a dynamic offset.

The Rust `cellscript_artifact_checker::transcript::PackedTranscript` exposes
`chunks`, `descriptor_hash` and `digest`. Descriptors use u32 packed byte
coordinates and preserve the declared length of the domain, including
trailing zeros. Two different descriptors can yield the same digest.
The generated TypeScript builder exposes `signingTranscripts` and
`packedTranscriptDigest(index, packed, input)` for artifacts that use the
operation. Both evaluators require actual argument values and packed bytes.
The site index selects an admitted operation. The caller must independently
bind the provided values to the execution and the correct deployment.

CSARG and CSPOL encoding and ordinary signing remain unchanged. This profile
does not specify direct messages, arbitrary control flow, CPC key transitions,
or a complete Co-Build, channel or post-quantum signing scheme. Preserve
opaque protocol bytes and use the protocol's signer and final transaction
verification when the required scope cannot be reproduced.
