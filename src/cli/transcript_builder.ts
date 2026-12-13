
// SPDX-License-Identifier: MIT
// Included only for artifacts with checked packed-transaction hash operations.
export interface PackedTranscript {
  personalization: Uint8Array;
  prefix: Uint8Array;
  spans: readonly {offset: number; length: number}[];
  suffix: Uint8Array;
}

// BLAKE2b-256 with a sequential parameter block. Keep one pending block so
// that a full final block receives the finalization flag instead of a new one.
function transcriptBlake2b(personalization: Uint8Array, chunks: readonly Uint8Array[]): Uint8Array {
  const iv = [
    0x6a09e667f3bcc908n, 0xbb67ae8584caa73bn, 0x3c6ef372fe94f82bn, 0xa54ff53a5f1d36f1n,
    0x510e527fade682d1n, 0x9b05688c2b3e6c1fn, 0x1f83d9abfb41bd6bn, 0x5be0cd19137e2179n,
  ];
  const permutations = [
    "0123456789abcdef", "ea489fd61c02b753", "b8c052fdae367194", "7931dcbe265a40f8",
    "905724afe1bc683d", "2c6a0b834d75fe19", "c51fed4a0763928b", "db7ec13950f4862a",
    "6fe9b308c2d714a5", "a2847615fb9e3cd0",
  ];
  const state = iv.slice();
  const domain = new DataView(new ArrayBuffer(16));
  new Uint8Array(domain.buffer).set(personalization);
  state[0] ^= 0x01010020n;
  state[6] ^= domain.getBigUint64(0, true);
  state[7] ^= domain.getBigUint64(8, true);
  const block = new Uint8Array(128);
  const view = new DataView(block.buffer);
  let pending = 0, total = 0n;
  const word = (x: bigint) => BigInt.asUintN(64, x);
  const rotate = (x: bigint, n: bigint) => word((x >> n) | (x << (64n - n)));
  function compress(final: boolean): void {
    total += BigInt(pending);
    const v = state.concat(iv);
    v[12] ^= total;
    if (final) v[14] ^= 0xffffffffffffffffn;
    block.fill(0, pending);
    for (let round = 0; round < 12; round++) {
      const permutation = permutations[round % 10];
      for (let i = 0; i < 8; i++) {
        const a = i % 4, step = i < 4 ? 0 : 1;
        const b = 4 + ((a + step) % 4);
        const c = 8 + ((a + 2 * step) % 4);
        const d = 12 + ((a + 3 * step) % 4);
        const x = view.getBigUint64(parseInt(permutation[2 * i], 16) * 8, true);
        const y = view.getBigUint64(parseInt(permutation[2 * i + 1], 16) * 8, true);
        v[a] = word(v[a] + v[b] + x);
        v[d] = rotate(v[d] ^ v[a], 32n);
        v[c] = word(v[c] + v[d]);
        v[b] = rotate(v[b] ^ v[c], 24n);
        v[a] = word(v[a] + v[b] + y);
        v[d] = rotate(v[d] ^ v[a], 16n);
        v[c] = word(v[c] + v[d]);
        v[b] = rotate(v[b] ^ v[c], 63n);
      }
    }
    for (let i = 0; i < 8; i++) state[i] ^= v[i] ^ v[i + 8];
    pending = 0;
  }
  for (const bytes of chunks) {
    for (let pos = 0; pos < bytes.length;) {
      if (pending === block.length) compress(false);
      const count = Math.min(block.length - pending, bytes.length - pos);
      block.set(bytes.subarray(pos, pos + count), pending);
      pos += count;
      pending += count;
    }
  }
  compress(true);
  const out = new DataView(new ArrayBuffer(32));
  for (let i = 0; i < 4; i++) out.setBigUint64(i * 8, state[i], true);
  return new Uint8Array(out.buffer);
}

/** Evaluate a resolved call. This does not establish signer authority. */
export function packedTranscriptDigest(index: number, packed: Uint8Array, input: PackedTranscript): Uint8Array {
  if (!Number.isSafeInteger(index) || index < 0 || index >= signingTranscripts.length ||
      !(packed instanceof Uint8Array) || packed.length > 0xffffffff ||
      !(input.personalization instanceof Uint8Array) || input.personalization.length > 16 ||
      !(input.prefix instanceof Uint8Array) || input.prefix.length > 256 ||
      !(input.suffix instanceof Uint8Array) || input.suffix.length > 256 ||
      !Array.isArray(input.spans) || input.spans.length > 32) {
    throw new Error("Unknown transcript site or out-of-bounds parameters");
  }
  const chunks = [input.prefix];
  for (const {offset, length} of input.spans) {
    if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) ||
        offset < 0 || length < 0 || offset > packed.length || length > packed.length - offset) {
      throw new Error("Packed transaction span is out of bounds");
    }
    chunks.push(packed.subarray(offset, offset + length));
  }
  chunks.push(input.suffix);
  return transcriptBlake2b(input.personalization, chunks);
}
