// SPDX-License-Identifier: MIT
// Shared by the unanimous CPC and ordered proof-selected wallet profiles.
export type CpcEncoding =
  | {kind: "fixed"; bytes: number}
  | {kind: "u32-le"; minimum: number; maximum: number};
export type CpcMember = {algorithm: number; key: string; verifier: string; encoding: CpcEncoding};

function cpcCheck(ok: unknown, reason: string): asserts ok {
  if (!ok) throw new Error("CPC review: " + reason);
}

function cpcShape(value: object, ...keys: string[]) {
  cpcCheck(value && typeof value === "object" && !Array.isArray(value) &&
    Object.keys(value).length === keys.length && keys.every(key =>
      Object.prototype.hasOwnProperty.call(value, key)), "unexpected fields");
}

function cpcHashBytes(value: string): number[] {
  cpcCheck(typeof value === "string" && /^0x[0-9a-f]{64}$/.test(value), "expected a canonical hash");
  return Array.from({length: 32}, (_, i) => parseInt(value.slice(2 + i * 2, 4 + i * 2), 16));
}

function cpcMember(member: CpcMember): CpcMember {
  cpcShape(member, "algorithm", "key", "verifier", "encoding");
  const {algorithm, key, verifier, encoding} = member;
  lockReviewWord(algorithm);
  cpcCheck(cpcHashBytes(key).some(Boolean) && cpcHashBytes(verifier).some(Boolean), "empty key or verifier");
  if (encoding.kind === "fixed") {
    cpcShape(encoding, "kind", "bytes");
    const bytes = lockReviewWord(encoding.bytes);
    cpcCheck(bytes > 0 && bytes <= 65536, "invalid fixed proof width");
    return {algorithm, key, verifier, encoding: {kind: "fixed", bytes}};
  }
  cpcCheck(encoding.kind === "u32-le", "unsupported proof encoding");
  cpcShape(encoding, "kind", "minimum", "maximum");
  const minimum = lockReviewWord(encoding.minimum), maximum = lockReviewWord(encoding.maximum);
  cpcCheck(minimum > 0 && minimum <= maximum && maximum <= 65532, "invalid framed proof bounds");
  return {algorithm, key, verifier, encoding: {kind: "u32-le", minimum, maximum}};
}

const cpcByteLimit = 16 * 1024 * 1024;

function cpcSnapshot(packed: Uint8Array, spent: ResolvedLockCell) {
  cpcCheck(packed instanceof Uint8Array && spent.out_point instanceof Uint8Array && spent.out_point.length === 36 &&
    spent.output instanceof Uint8Array && spent.data instanceof Uint8Array &&
    packed.length + spent.output.length + spent.data.length <= cpcByteLimit, "invalid or oversized input");
  const tx = new Uint8Array(packed);
  const cell = {out_point: new Uint8Array(spent.out_point), output: new Uint8Array(spent.output), data: new Uint8Array(spent.data)};
  return {tx, cell};
}

function cpcCommitment(bytes: Uint8Array) {
  const domain = new TextEncoder().encode("ckb-default-hash");
  return "0x" + lockReviewHex(transcriptBlake2b(domain, [bytes]));
}

function cpcWord(value: number) {
  const word = new Uint8Array(4);
  new DataView(word.buffer).setUint32(0, lockReviewWord(value), true);
  return word;
}

function cpcJoin(parts: readonly Uint8Array[]) {
  const result = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
  let offset = 0;
  for (const part of parts) {
    result.set(part, offset);
    offset += part.length;
  }
  return result;
}

// Both tables and nonempty dynamic vectors carry total size and field offsets.
function cpcTable(...fields: Uint8Array[]) {
  let size = 4 * (fields.length + 1);
  const offsets = fields.map(field => {
    const start = size;
    size += field.length;
    return cpcWord(start);
  });
  return cpcJoin([cpcWord(size), ...offsets, ...fields]);
}

function cpcBytes(bytes: Uint8Array) {
  return cpcJoin([cpcWord(bytes.length), bytes]);
}

function cpcWithApprovals(raw: Uint8Array, head: Uint8Array, payload: Uint8Array) {
  const empty = new Uint8Array();
  const extra = cpcBytes(cpcTable(cpcBytes(payload), empty, empty));
  return cpcTable(raw, cpcTable(head, extra));
}

function cpcEncodedProof(encoding: CpcEncoding, proof: Uint8Array) {
  return encoding.kind === "fixed" ? proof : cpcBytes(proof);
}

function cpcResponseBytes(hex: string, encoding: CpcEncoding) {
  const min = encoding.kind === "fixed" ? encoding.bytes : encoding.minimum;
  const max = encoding.kind === "fixed" ? encoding.bytes : encoding.maximum;
  cpcCheck(typeof hex === "string" && hex.length >= 2 + 2 * min && hex.length <= 2 + 2 * max &&
    hex.length % 2 === 0 && /^0x[0-9a-f]+$/.test(hex), "invalid raw proof or length");
  const proof = new Uint8Array(hex.length / 2 - 1);
  for (let i = 0; i < proof.length; i++) proof[i] = parseInt(hex.slice(2 + i*2, 4 + i*2), 16);
  return proof;
}
