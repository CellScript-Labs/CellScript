// SPDX-License-Identifier: MIT
// The only permitted edit is repartitioning the dedicated zero-filled
// approval Lock. No caller-supplied replacement transaction is accepted.
export type CpcResizeSource = {
  packed: Uint8Array; spent: ResolvedLockCell; deployment: CpcDeployment;
  decode: (data: Uint8Array) => CpcPolicy; layout: CpcSigningLayout;
  responses: readonly CpcSigningResponse[]; verify: CpcProofVerifier;
};

function cpcResizeTrial(source: CpcResizeSource, requested: readonly number[]) {
  const {decode, verify} = source;
  const {tx, cell} = cpcSnapshot(source.packed, source.spent);
  const deployment = structuredClone(source.deployment);
  const {walletLockHash, widths, received} = cpcSigningInputs(source.layout, source.responses, verify);
  cpcCheck(Array.isArray(requested) && requested.length === widths.length, "reservation count changed");
  const next = Array.from(requested, n => {
    cpcCheck(lockReviewWord(n) > 0 && n <= 65536, "invalid reservation width");
    return n;
  });
  cpcCheck(next.some((n, i) => n !== widths[i]), "unchanged reservations");

  // Check every old response, even those which cannot be transferred.
  const proofs = new Map<number, string>();
  const seals = new Map<number, Uint8Array>();
  const prior = prepareCpcSigning(tx, cell, deployment, decode, {walletLockHash, widths},
    Array.from(received.values()), (request, proof) => {
      const seal = request.stage === "policy" ? cpcEncodedProof(request.member.encoding, proof.slice()) : proof;
      proofs.set(request.writer, cpcCommitment(seal));
      if (request.stage === "policy") seals.set(request.writer, seal);
      return verify(request, proof);
    });
  const [raw, slots] = lockReviewTable(tx, 2);
  const [head] = lockReviewTable(slots, 2);
  const packed = cpcWithApprovals(raw, head, new Uint8Array(next.reduce((a,b) => a+b, 0)));
  const layout = {walletLockHash, widths: next};
  const resume = (responses: CpcSigningResponse[]) => {
    const result = prepareCpcSigning(packed, cell, deployment, decode, layout, responses, verify);
    cpcCheck(result.stage === "policy" && result.review.context === prior.review.context &&
      result.review.digest === prior.review.digest && result.review.descriptor === prior.review.descriptor,
      "policy changed during reservation review");
    return result;
  };
  const target = resume([]);
  const {mode, context, digest, descriptor, policy} = target.review;
  // A replay with all members may report assembled proof sizes. The sealed
  // coordinates to compare are those of the two original unsigned proposals.
  let offset = 0;
  const writers = target.review.ranges.map(({writer, offset: start, length}) => {
    const before = {offset, length: widths[writer]};
    offset += before.length;
    const status = !received.has(writer) ? "unsigned" as const :
      before.offset === start && before.length === length ? "eligible" as const : "seal-changed" as const;
    return {writer, member: target.review.members[writer], before, after: {offset: start, length},
      status, proof: proofs.get(writer) ?? null};
  });
  const wallet = {writer: widths.length, walletLockHash, proof: proofs.get(widths.length) ?? null,
    status: "waiting-for-predecessors" as const};
  // Rust commits to the entire packed candidate including all Molecule
  // offsets. Keep the incomplete candidate private and expose only its hash.
  function candidate(sizes: number[], keep: (writer: number) => boolean) {
    const parts = sizes.map((n, i) => (keep(i) ? seals.get(i) : undefined) ?? new Uint8Array(n));
    const bytes = cpcWithApprovals(raw, head, cpcJoin(parts));
    cpcCheck(bytes.length + cell.output.length + cell.data.length <= cpcByteLimit, "oversized partial layout");
    return cpcCommitment(bytes);
  }
  const priorCandidate = prior.stage === "assembled" ? cpcCommitment(prior.packed) : candidate(widths, () => true);
  const maximalCandidate = candidate(next, i => writers[i].status === "eligible");
  const review = {mode, context, policy, digest, descriptor, priorStage: prior.stage,
    original: cpcCommitment(tx), proposed: cpcCommitment(packed), priorCandidate, maximalCandidate, writers, wallet};
  return {review, packed, layout, received, target, resume, candidate};
}

/** Compare the original reservations with the requested widths. The review
 * contains proof commitments, never proof bytes or transferable responses. */
export function previewCpcResize(source: CpcResizeSource, widths: readonly number[]) {
  return cpcResizeTrial(source, widths).review;
}

export type CpcResizeReview = ReturnType<typeof previewCpcResize>;

// Follow only the bounded, regenerated shape. A JSON round trip can reorder
// object keys but must preserve array order and every field.
function cpcSameReview(expected: unknown, actual: unknown): boolean {
  if (expected === null || typeof expected !== "object") return expected === actual;
  if (!actual || typeof actual !== "object" || Array.isArray(expected) !== Array.isArray(actual)) return false;
  if (Array.isArray(expected) && Array.isArray(actual) && expected.length !== actual.length) return false;
  const entries = Object.entries(expected);
  return entries.length === Object.keys(actual).length && entries.every(([key, value]) =>
    Object.prototype.hasOwnProperty.call(actual, key) && cpcSameReview(value, (actual as Record<string, unknown>)[key]));
}

/** Rebuild the preview and explicitly authorize a subset of eligible writers.
 * Dispatch no signer. A changed or moved reservation and the final wallet
 * always need fresh responses. An invalid choice rejects the entire import. */
export function resizeCpcSigning(
  source: CpcResizeSource, widths: readonly number[], reviewed: CpcResizeReview,
  permit: (review: CpcResizeReview) => readonly number[]
) {
  const {review, packed, layout, received, target, resume, candidate} = cpcResizeTrial(source, widths);
  cpcCheck(cpcSameReview(review, reviewed), "stale reservation review");
  const selected = permit(structuredClone(review));
  cpcCheck(Array.isArray(selected) && selected.length <= review.writers.length, "invalid approval selection");
  const keep = new Set<number>();
  for (const writer of selected) {
    cpcCheck(review.writers[lockReviewWord(writer)]?.status === "eligible" && !keep.has(writer),
      "ineligible or repeated writer " + writer);
    keep.add(writer);
  }
  const responses: CpcSigningResponse[] = [];
  for (const {writer, id} of target.pending) {
    if (!keep.has(writer)) continue;
    const previous = received.get(writer);
    cpcCheck(previous, "missing previous response");
    responses.push({writer, request: id, proof: previous.proof});
  }
  const state = resume(responses);
  const importedCandidate = candidate(layout.widths, i => keep.has(i));
  return {packed, layout, responses, state, importedCandidate};
}
