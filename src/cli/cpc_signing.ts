// SPDX-License-Identifier: MIT
// Stateless replay of the unanimous policy followed by a standard secp Lock.
// The caller pins the Lock and verifies each raw proof against its exact request.
export type CpcSigningLayout = {walletLockHash: string; widths: readonly number[]};
export type CpcSigningRequest = {
  id: string; writer: number; context: string; descriptor: string; digest: string;
} & ({stage: "policy"; member: CpcMember} | {stage: "wallet"; walletLockHash: string});
export type CpcSigningResponse = {writer: number; request: string; proof: string};
export type CpcProofVerifier = (request: CpcSigningRequest, proof: Uint8Array) => boolean;
export type CpcSigningSource = {
  packed: Uint8Array; spent: ResolvedLockCell; deployment: CpcDeployment;
  decode: (data: Uint8Array) => CpcPolicy; layout: CpcSigningLayout;
  responses: readonly CpcSigningResponse[]; verify: CpcProofVerifier;
};

// Match the native schedule fields that are derivable from this wallet's
// inputs. The native session ID additionally binds the admitted preparation.
export type CpcSigningStep = {
  predecessors: number[]; wave: number; input_bytes: {minimum: number; maximum: number};
};
export type CpcSigningProgress = {
  candidate: string; stage: "unsigned" | "partially-authorized" | "awaiting-final-verification";
  writers: ("waiting" | "ready" | "accepted")[];
};

/** Compare with the native signing schedule at the same candidate hash.
 * The reservation belongs to the proposal. The length and current offsets
 * include any u32 framing. Only an accepted response has a seal hash. */
export type CpcSealPlacement = {
  writer: number;
  reservation: {
    slot: number; field: {kind: "lock"}; offset: number; placeholder: number; minimum: number; maximum: number;
  };
  unsigned_packed_offset: number; payload_offset: number; packed_offset: number; length: number;
  seal_hash: string | null;
};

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

// Keep the slice origins in the actual transaction. A CPC payload can
// contain several individually bounded proofs and exceed a single view.
function cpcLockPayloads(tx: Uint8Array) {
  const [, slots] = lockReviewTable(tx, 2);
  return lockReviewTable(slots, 2).map(slot => {
    const [lock] = lockReviewTable(lockReviewFixed(slot, 1, tx.length), 3);
    return lockReviewFixed(lock, 1, tx.length);
  });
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

function cpcSigningInputs(layout: CpcSigningLayout, responses: readonly CpcSigningResponse[], verify: CpcProofVerifier) {
  cpcShape(layout, "walletLockHash", "widths");
  const walletLockHash = layout.walletLockHash;
  const lockHash = new Uint8Array(cpcHashBytes(walletLockHash));
  cpcCheck(Array.isArray(layout.widths) && layout.widths.length < 32, "reserve one writer for the wallet");
  const widths = Array.from(layout.widths, lockReviewWord);
  cpcCheck(Array.isArray(responses) && responses.length <= widths.length + 1 && typeof verify === "function",
    "invalid response set or missing verifier");
  const received = new Map<number, CpcSigningResponse>();
  for (let i = 0; i < responses.length; i++) {
    const response = responses[i];
    cpcShape(response, "writer", "request", "proof");
    const {writer, request, proof} = response;
    cpcCheck(lockReviewWord(writer) <= widths.length && !received.has(writer), "unknown or repeated writer");
    cpcCheck(writer !== widths.length || i === widths.length, "wallet response before all policy proofs");
    received.set(writer, {writer, request, proof});
  }
  return {walletLockHash, widths, lockHash, received};
}

/** Replay the original zero-filled proposal and any previously collected responses.
 * Supply raw proofs as lowercase 0x hex. The callback must check the signature,
 * signer and verifier. Assembly does not establish final Script or node acceptance. */
export function prepareCpcSigning(
  packed: Uint8Array, spent: ResolvedLockCell, trust: CpcDeployment,
  decode: (data: Uint8Array) => CpcPolicy, layout: CpcSigningLayout,
  responses: readonly CpcSigningResponse[], verify: CpcProofVerifier
) {
  const {walletLockHash, widths, lockHash, received} = cpcSigningInputs(layout, responses, verify);
  const {tx, cell} = cpcSnapshot(packed, spent);
  const review = reviewCpcTransition(tx, cell, trust, decode, {kind: "reservations", widths});
  const [raw, slots] = lockReviewTable(tx, 2);
  const [head, extra] = lockReviewTable(slots, 2);
  const headBytes = lockReviewFixed(head, 1, tx.length);
  const [wallet, inputType, outputType] = lockReviewTable(headBytes, 3);
  for (const field of [inputType, outputType]) {
    if (field.length) lockReviewFixed(field, 1, tx.length);
  }
  // All growing writers may arrive before any of the shrinking ones.
  const growth = review.ranges.reduce((sum, range) => sum + Math.max(0, range.maximum - range.length), 0);
  cpcCheck(tx.length + growth + cell.output.length + cell.data.length <= cpcByteLimit, "oversized partial proof layout");
  const zero = lockReviewFixed(wallet, 1, 65);
  cpcCheck(zero.length === 65 && zero.every(n => n === 0), "start with an empty 65-byte wallet seal");
  const utf8 = new TextEncoder();
  cpcCheck(cpcCommitment(lockReviewCell(cell.output)) === walletLockHash, "wrong wallet Lock");
  const proposal = cpcCommitment(tx);
  const context = review.context;
  // Policy messages contain the Type identity and the raw transaction.
  // The wallet hashes the raw hash and two u64-framed witness bodies.
  const policyBytes = 32 + raw.length;
  const steps: CpcSigningStep[] = review.members.map(() => ({
    wave: 0, predecessors: [], input_bytes: {minimum: policyBytes, maximum: policyBytes}
  }));
  const walletBytes = (bound: "minimum" | "maximum") => review.ranges.reduce(
    (sum, range) => sum + range[bound] - range.length,
    32 + 8 + headBytes.length + 8 + lockReviewFixed(extra, 1, tx.length).length
  );
  steps.push({wave: 1, predecessors: review.ranges.map(r => r.writer),
    input_bytes: {minimum: walletBytes("minimum"), maximum: walletBytes("maximum")}});
  function progress(bytes: Uint8Array): CpcSigningProgress {
    return {
      candidate: bytes === tx ? proposal : cpcCommitment(bytes),
      stage: !received.size ? "unsigned" : received.size === steps.length ? "awaiting-final-verification" : "partially-authorized",
      writers: steps.map(({predecessors}, i) => received.has(i) ? "accepted" :
        predecessors.every(j => received.has(j)) ? "ready" : "waiting")
    };
  }
  function requestId(writer: number, digest: string, descriptor: string) {
    const binding = [review.mode, context, proposal, widths, walletLockHash, writer, digest, descriptor];
    return cpcCommitment(utf8.encode("cellscript-cpc-wallet-request-v1\0" + JSON.stringify(binding)));
  }
  const pending: CpcSigningRequest[] = [];
  function check(request: CpcSigningRequest, encoding: CpcEncoding) {
    const response = received.get(request.writer);
    if (!response) {
      pending.push(request);
      return;
    }
    cpcCheck(response.request === request.id, "stale request for writer " + request.writer);
    const proof = cpcResponseBytes(response.proof, encoding);
    // The verifier cannot change the policy or the bytes subsequently encoded.
    cpcCheck(verify(structuredClone(request), proof.slice()) === true, "proof rejected for writer " + request.writer);
    return proof;
  }
  const seals: Uint8Array[] = [];
  const {digest, descriptor} = review;
  for (const [writer, member] of review.members.entries()) {
    const id = requestId(writer, digest, descriptor);
    const proof = check({stage: "policy", id, writer, member, digest, descriptor, context}, member.encoding);
    seals.push(proof ? cpcEncodedProof(member.encoding, proof) : new Uint8Array(widths[writer]));
  }
  function schedule(bytes: Uint8Array, walletSeal: Uint8Array = zero) {
    const status = progress(bytes);
    const original = cpcLockPayloads(tx);
    const current = bytes === tx ? original : cpcLockPayloads(bytes);
    const cursor = [0, 0];
    const placements: CpcSealPlacement[] = [];
    const ranges = [...review.ranges, {writer: widths.length, offset: 0, length: 65, minimum: 65, maximum: 65}];
    for (const {writer, offset, length: placeholder, minimum, maximum} of ranges) {
      const slot = writer === widths.length ? 0 : 1;
      const expected = slot === 0 ? walletSeal : seals[writer];
      const start = cursor[slot];
      const value = current[slot].subarray(start, start + expected.length);
      const accepted = status.writers[writer] === "accepted";
      cpcCheck(value.length === expected.length && value.every((v, i) => v === expected[i]), "changed seal for writer " + writer);
      cpcCheck(accepted ? value.length >= minimum && value.length <= maximum : value.length === placeholder,
        "invalid placed length for writer " + writer);
      placements.push({
        writer, reservation: {field: {kind: "lock"}, slot, offset, placeholder, minimum, maximum},
        unsigned_packed_offset: original[slot].byteOffset - tx.byteOffset + offset,
        payload_offset: start, packed_offset: value.byteOffset - bytes.byteOffset, length: value.length,
        seal_hash: accepted ? cpcCommitment(value) : null
      });
      cursor[slot] += value.length;
    }
    cpcCheck(current.every((field, i) => cursor[i] === field.length), "unassigned CPC seal bytes");
    return {steps, progress: status, placements};
  }
  if (!received.size) return {stage: "policy" as const, review, pending, ...schedule(tx)};
  const payload = cpcJoin(seals);
  const candidate = cpcWithApprovals(raw, head, payload);
  if (pending.length) return {stage: "policy" as const, review, pending, ...schedule(candidate)};
  const resolved = reviewCpcTransition(candidate, cell, trust, decode, {kind: "assembled"});
  cpcCheck(resolved.context === context && resolved.digest === digest, "policy changed during assembly");
  const message = reviewResolvedLockMessage(candidate, [cell], lockHash, {kind: "secp-sighash"});
  const walletDigest = "0x" + lockReviewHex(Uint8Array.from(message.digest));
  const writer = widths.length;
  const id = requestId(writer, walletDigest, message.descriptor);
  const seal = check({stage: "wallet", id, writer, digest: walletDigest, descriptor: message.descriptor,
    context, walletLockHash}, {kind: "fixed", bytes: 65});
  if (!seal) return {stage: "wallet" as const, review: resolved, pending, ...schedule(candidate)};
  const signedHead = cpcBytes(cpcTable(cpcBytes(seal), inputType, outputType));
  const signed = cpcWithApprovals(raw, signedHead, payload);
  const final = reviewResolvedLockMessage(signed, [cell], lockHash, {kind: "secp-sighash"});
  cpcCheck(final.digest.every((byte, index) => byte === message.digest[index]), "wallet message changed during assembly");
  return {stage: "assembled" as const, review: resolved, pending, packed: signed, ...schedule(signed, seal)};
}

// Snapshot the response set before entering any application callback.
// Keep framed copies private so verification cannot change the replay.
function cpcSigningSource(source: CpcSigningSource) {
  const {decode, verify} = source;
  const {tx, cell} = cpcSnapshot(source.packed, source.spent);
  const deployment = structuredClone(source.deployment);
  const {walletLockHash, widths, received} = cpcSigningInputs(source.layout, source.responses, verify);
  const replay = () => {
    const seals = new Map<number, Uint8Array>();
    const prior = prepareCpcSigning(tx, cell, deployment, decode, {walletLockHash, widths},
      Array.from(received.values()), (request, proof) => {
        if (request.stage === "policy") seals.set(request.writer, cpcEncodedProof(request.member.encoding, proof.slice()));
        return verify(request, proof);
      });
    return {prior, seals};
  };
  return {tx, cell, deployment, decode, verify, walletLockHash, widths, received, replay};
}

/** Compare with a trusted local Approval review. Only the first pending
 * member can be the rejecting child. This neither runs the Type nor
 * returns a transaction containing the synthetic proofs. */
export function previewCpcApproval(source: CpcSigningSource) {
  const {tx, cell, deployment, decode, replay} = cpcSigningSource(source);
  const {prior, seals} = replay();
  cpcCheck(prior.stage === "policy" && prior.pending.length > 0, "no pending policy approval");
  const request = prior.pending[0];
  const {members, context, digest, descriptor} = prior.review;
  const parts = members.map(({encoding}, writer) => {
    const accepted = seals.get(writer);
    if (accepted) return accepted;
    const maximum = encoding.kind === "fixed" ? encoding.bytes : encoding.maximum;
    return cpcEncodedProof(encoding, new Uint8Array(maximum));
  });
  const [raw, slots] = lockReviewTable(tx, 2);
  const [head] = lockReviewTable(slots, 2);
  const probe = cpcWithApprovals(raw, head, cpcJoin(parts));
  const review = reviewCpcTransition(probe, cell, deployment, decode, {kind: "assembled"});
  cpcCheck(review.context === context && review.digest === digest && review.descriptor === descriptor,
    "policy changed during approval review");
  return {request, candidate: prior.progress.candidate, probe: cpcCommitment(probe), ranges: review.ranges};
}
