// SPDX-License-Identifier: MIT
// Native unanimous CPC review. The application authenticates the network,
// policy Type, live input, state decoder and approved verifier interfaces.
export type CpcEncoding =
  | {kind: "fixed"; bytes: number}
  | {kind: "u32-le"; minimum: number; maximum: number};
export type CpcMember = {algorithm: number; key: string; verifier: string; encoding: CpcEncoding};
export type CpcPolicy = {revision: bigint; members: readonly CpcMember[]};
export type CpcDeployment = {
  chainId: string; genesisHash: string; typeHash: string;
  rotation: {from: number; to: number} | null;
};
export type CpcProofLayout =
  | {kind: "reservations"; widths: readonly number[]}
  | {kind: "assembled"};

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

function cpcPolicy(input: CpcPolicy): CpcPolicy {
  cpcShape(input, "revision", "members");
  const {revision, members} = input;
  cpcCheck(typeof revision === "bigint" && revision >= 0n && revision < (1n << 64n), "revision must be a u64 bigint");
  cpcCheck(Array.isArray(members) && members.length > 0 && members.length <= 32, "invalid member count");
  const ordered = Array.from(members, cpcMember);
  cpcCheck(new Set(ordered.map(m => m.key)).size === ordered.length, "repeated key");
  cpcCheck(ordered.every((m, i) => !i || ordered[i-1].algorithm < m.algorithm), "unordered or repeated algorithm");
  return {revision, members: ordered};
}

function cpcApprovals(old: CpcPolicy | null, next: CpcPolicy, rotation: CpcDeployment["rotation"]) {
  cpcCheck(next.revision === (old ? old.revision + 1n : 0n), "stale, skipped or exhausted revision");
  if (!old) return [...next.members];
  for (const current of old.members) {
    const kept = next.members.find(m => m.algorithm === current.algorithm);
    if (!kept) {
      cpcCheck(old.members.length === 1 && next.members.length === 1 &&
        rotation?.from === current.algorithm && rotation.to === next.members[0].algorithm,
        "algorithm retirement outside the pinned rotation");
    } else {
      cpcCheck(kept.verifier === current.verifier && JSON.stringify(kept.encoding) === JSON.stringify(current.encoding),
        "changed verifier or proof encoding");
    }
  }
  const approvals = [...old.members];
  for (const member of next.members) {
    const prior = old.members.find(m => m.key === member.key);
    if (prior) cpcCheck(prior.algorithm === member.algorithm, "key reassigned across algorithms");
    else approvals.push(member);
  }
  cpcCheck(approvals.length <= 32, "too many approvals");
  return approvals;
}

// Match the adapter's struct order. Only a validated unsigned revision
// is emitted as decimal text, avoiding a lossy bigint to Number conversion.
function cpcPolicyJson(policy: CpcPolicy | null): string {
  if (!policy) return "null";
  const members = policy.members.map(m => ({
    algorithm: m.algorithm, key: cpcHashBytes(m.key), verifier: cpcHashBytes(m.verifier), encoding: m.encoding
  }));
  return '{"revision":' + policy.revision.toString() + ',"members":' + JSON.stringify(members) + '}';
}

function cpcRanges(lock: Uint8Array, approvals: CpcMember[], layout: CpcProofLayout) {
  cpcCheck(layout.kind === "reservations" || layout.kind === "assembled", "unknown proof layout");
  const reserved = layout.kind === "reservations";
  if (reserved) {
    cpcShape(layout, "kind", "widths");
    cpcCheck(Array.isArray(layout.widths) && layout.widths.length === approvals.length &&
      lock.every(byte => byte === 0), "expected one zero reservation per approval");
  } else cpcShape(layout, "kind");
  let cursor = 0;
  const ranges = approvals.map(({encoding}, writer) => {
    const offset = cursor;
    const fixed = encoding.kind === "fixed";
    const minimum = fixed ? encoding.bytes : encoding.minimum + 4;
    const maximum = fixed ? encoding.bytes : encoding.maximum + 4;
    const length = reserved ? lockReviewWord(layout.widths[writer]) :
      fixed ? encoding.bytes : 4 + lockReviewU32(lock, offset);
    cpcCheck(reserved ? length > 0 && length <= 65536 : length >= minimum && length <= maximum,
      "invalid reservation or proof length");
    cursor += length;
    cpcCheck(cursor <= lock.length, "truncated proof");
    return {writer, offset, length, minimum, maximum};
  });
  cpcCheck(cursor === lock.length, "trailing proof bytes");
  return ranges;
}

function cpcMessage(tx: Uint8Array, raw: Uint8Array, identity: Uint8Array) {
  const personalization = new TextEncoder().encode("cs-cpc-auth-v1");
  const input = {personalization, prefix: identity, suffix: new Uint8Array(),
                 spans: [{offset: 12, length: raw.length}]};
  const locations = new Set<string>();
  for (let i = 0; i < signingTranscripts.length; i++) {
    const site = packedSite(i);
    const location = JSON.stringify([site.entry, site.block, site.operation]);
    cpcCheck(!locations.has(location), "duplicate signing operation");
    locations.add(location);
    const c = site.constraints;
    cpcCheck(site.profile === "cellscript-packed-transaction-blake2b-256-v1" &&
      site.personalization.kind === "local" && site.frames.length === 0 &&
      c.personalization.kind === "literal" && c.prefix.kind === "width" &&
      c.suffix.kind === "literal" && c.offsets.kind === "ordered" &&
      c.lengths.kind === "ordered", "unexpected signing operation");
    const start = c.offsets.values[0], length = c.lengths.values[0];
    cpcCheck(start?.kind === "literal" && start.value === 12 &&
      length?.kind === "packed-u32-le" && length.offset === 8 && length.subtract === 12 && length.add === 0,
      "expected the complete raw transaction");
    checkTranscriptArguments(i, tx, input);
  }
  return reviewPackedTranscript(0, tx, input);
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

/** Review the unanimous CPC policy against an independently pinned deployment.
 * Offsets are relative to the second witness Lock payload. This checks framing
 * and authority selection only. Verify signatures and all Script groups separately. */
export function reviewCpcTransition(
  packed: Uint8Array, spent: ResolvedLockCell, trust: CpcDeployment,
  decode: (data: Uint8Array) => CpcPolicy, layout: CpcProofLayout
) {
  cpcShape(trust, "chainId", "genesisHash", "typeHash", "rotation");
  const {chainId, genesisHash, typeHash, rotation} = trust;
  cpcCheck(typeof chainId === "string" && chainId.length > 0, "missing chain ID");
  cpcHashBytes(genesisHash);
  const identity = cpcHashBytes(typeHash);
  if (rotation !== null) cpcShape(rotation, "from", "to");
  const rule = rotation === null ? null : {from: lockReviewWord(rotation.from), to: lockReviewWord(rotation.to)};
  const {tx, cell: {out_point: point, output: oldOutput, data: oldData}} = cpcSnapshot(packed, spent);
  const [raw, slots] = lockReviewTable(tx, 2);
  const [version, deps, headers, inputs, outputs, data] = lockReviewTable(raw, 6);
  cpcCheck(version.length === 4 && lockReviewU32(version) === 0, "unsupported transaction version");
  lockReviewRows(deps, 37, 64);
  lockReviewRows(headers, 32, 64);
  const rows = lockReviewRows(inputs, 44, 1);
  cpcCheck(rows.length === 1 && point.every((b, i) => b === rows[0][8+i]), "input OutPoint mismatch");
  const [out] = lockReviewTable(outputs, 1);
  const nextData = lockReviewFixed(lockReviewTable(data, 1)[0], 1, 4 * 1024 * 1024);
  lockReviewCell(oldOutput);
  lockReviewCell(out);
  const [capacity, lock, previousType] = lockReviewTable(oldOutput, 3);
  const [amount, successorLock, successor] = lockReviewTable(out, 3);
  const equal = (a: Uint8Array, b: Uint8Array) => a.length === b.length && a.every((v, i) => v === b[i]);
  cpcCheck(equal(capacity, amount) && equal(lock, successorLock), "changed custody or capacity");
  const [code, kind] = lockReviewTable(successor, 3);
  const utf8 = new TextEncoder(), ckb = utf8.encode("ckb-default-hash");
  const hash = (bytes: Uint8Array) => transcriptBlake2b(ckb, [bytes]);
  cpcCheck(kind[0] === 4 && lockReviewHex(code) === GENERATED_ARTIFACT_HASH &&
    "0x" + lockReviewHex(hash(successor)) === typeHash, "wrong Type deployment");
  cpcCheck(previousType.length ? equal(previousType, successor) : oldData.length === 0,
    "wrong predecessor Type or nonempty origin");
  const [head, extra] = lockReviewTable(slots, 2);
  lockReviewFixed(head, 1, tx.length);
  const [proofs, inputType, outputType] = lockReviewTable(lockReviewFixed(extra, 1, tx.length), 3);
  cpcCheck(inputType.length === 0 && outputType.length === 0, "expected a dedicated approval witness");
  const payload = lockReviewFixed(proofs, 1, 32 * 65536);
  const message = cpcMessage(tx, raw, new Uint8Array(identity));
  const previous = previousType.length ? cpcPolicy(decode(new Uint8Array(oldData))) : null;
  const next = cpcPolicy(decode(new Uint8Array(nextData)));
  const members = cpcApprovals(previous, next, rule);
  const ranges = cpcRanges(payload, members, layout);
  const rawHash = "0x" + lockReviewHex(hash(raw));
  const descriptor = message.descriptorHash;
  const fields = [genesisHash, chainId, identity, cpcHashBytes("0x" + cpcInterface),
    Array.from(point), Array.from(hash(oldOutput)), Array.from(hash(oldData)), rule].map(item => JSON.stringify(item));
  fields.push(cpcPolicyJson(previous), cpcPolicyJson(next), JSON.stringify(rawHash), JSON.stringify(descriptor));
  const context = hash(utf8.encode("cellscript-cpc-rotation-v2\0[" + fields.join(",") + "]"));
  return {mode: cpcMode, policy: typeHash, previous, next, members, ranges, rawHash, descriptor,
          digest: "0x" + message.digest, context: "0x" + lockReviewHex(context)};
}
