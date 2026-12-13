
// SPDX-License-Identifier: MIT
// Shared by wallet reviews and checked guest operations.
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

/** Rust signing request wire data. This review grants no write or signing authority. */
export interface ResolvedSigningTranscript {
  readonly mode: {kind: "direct"} | {kind: "blake2b256"; personalization: readonly number[]};
  readonly parts: readonly {
    frame: "raw" | "u32-le" | "u64-le";
    span: {offset: number; length: number};
  }[];
  readonly prefix: readonly number[];
  readonly suffix: readonly number[];
}

export type ResolvedSigningMessage =
  | {kind: "direct"; bytes: number[]}
  | {kind: "blake2b256"; digest: number[]};

/** Independently reconstruct a session message from the candidate and ordered
 * reads. Check the authenticated plan and verifier separately before signing. */
export function reviewSigningMessage(packed: Uint8Array, input: ResolvedSigningTranscript):
    {descriptor: string; message: ResolvedSigningMessage} {
  return resolveSigningMessage(packed, input);
}

function resolveSigningMessage(packed: Uint8Array, input: ResolvedSigningTranscript,
    check?: (normalized: ResolvedSigningTranscript, plain: boolean) => void):
    {descriptor: string; message: ResolvedSigningMessage} {
  const fields = (value: unknown, ...expected: string[]) => {
    if (!value || typeof value !== "object" || Array.isArray(value) ||
        Object.keys(value).length !== expected.length ||
        expected.some(key => !Object.prototype.hasOwnProperty.call(value, key))) {
      throw new Error("Invalid signing transcript fields");
    }
  };
  const bytes = (list: readonly number[], limit: number) => {
    if (!Array.isArray(list) || list.length > limit) throw new Error("Invalid signing local length");
    const result: number[] = [];
    for (const b of list) {
      if (!Number.isInteger(b) || b < 0 || b > 255) throw new Error("Invalid signing byte");
      result.push(b);
    }
    return result;
  };
  fields(input, "mode", "parts", "prefix", "suffix");
  if (!(packed instanceof Uint8Array) || packed.length > 0xffffffff ||
      !Array.isArray(input.parts) || input.parts.length > 32) throw new Error("Invalid signing message limits");
  const kind = input.mode.kind;
  if (kind !== "direct" && kind !== "blake2b256") throw new Error("Unknown signing message mode");
  if (kind === "direct") fields(input.mode, "kind");
  else fields(input.mode, "kind", "personalization");
  const personalization = input.mode.kind === "blake2b256" ? bytes(input.mode.personalization, 16) : [];
  const prefix = bytes(input.prefix, 256);
  const suffix = bytes(input.suffix, 256);
  const chunks: Uint8Array[] = [Uint8Array.from(prefix)];
  const parts: ResolvedSigningTranscript["parts"][number][] = [];
  let total = prefix.length + suffix.length;
  for (const item of input.parts) {
    fields(item, "frame", "span");
    fields(item.span, "length", "offset");
    const {offset, length} = item.span;
    if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) ||
        offset < 0 || length < 0 || offset > packed.length || length > packed.length - offset) {
      throw new Error("Signing span outside transaction");
    }
    const frame = item.frame;
    if (frame !== "raw") {
      if (frame !== "u32-le" && frame !== "u64-le") throw new Error("Unknown signing frame");
      const word = new DataView(new ArrayBuffer(frame === "u32-le" ? 4 : 8));
      word.setUint32(0, length, true);
      chunks.push(new Uint8Array(word.buffer));
      total += word.byteLength;
    }
    total += length;
    if (kind === "direct" && total > 65536) throw new Error("Direct signing message exceeds byte limit");
    parts.push({frame, span: {offset, length}});
    chunks.push(packed.subarray(offset, offset + length));
  }
  chunks.push(Uint8Array.from(suffix));
  const plain = kind === "blake2b256" && parts.every(p => p.frame === "raw");
  const mode: ResolvedSigningTranscript["mode"] = kind === "direct" ? {kind} : {kind, personalization};
  check?.({mode, parts, prefix, suffix}, plain);
  const profile = plain ? "cellscript-packed-transaction-blake2b-256-v1" : "cellscript-resolved-signing-message-v1";
  const value = plain ? {personalization, prefix, spans: parts.map(p => p.span), suffix} : {mode, parts, prefix, suffix};
  const utf8 = new TextEncoder();
  const hash = transcriptBlake2b(utf8.encode("ckb-default-hash"), [
    utf8.encode(profile), Uint8Array.of(0), utf8.encode(JSON.stringify(value))
  ]);
  const descriptor = Array.from(hash, b => b.toString(16).padStart(2, "0")).join("");
  if (kind === "direct") {
    const bytes: number[] = [];
    for (const chunk of chunks) for (const b of chunk) bytes.push(b);
    return {descriptor, message: {kind, bytes}};
  }
  return {descriptor, message: {kind, digest: Array.from(transcriptBlake2b(Uint8Array.from(personalization), chunks))}};
}
