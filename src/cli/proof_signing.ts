// SPDX-License-Identifier: MIT
// One packed Type hash per ordered proof. The wallet holds its own policy
// and authenticates the entire binding from the native preflight.
export type ProofWalletBinding = {
  profile: "cellscript-proof-wallet-v1";
  proposal: string; input_output: string; input_data: string;
  policy: string; wallet: string; common_request: string;
  routes: readonly {session: string; layout: string}[];
};

export type ProofSigningCall = {
  site: number; member: CpcMember; placeholder: number;
  personalization: readonly number[]; prefix: readonly number[]; suffix: readonly number[];
};

export type ProofSigningSource = {
  packed: Uint8Array; spent: ResolvedLockCell; binding: ProofWalletBinding;
  routes: readonly (readonly ProofSigningCall[])[];
};

// A response carries the complete encoded seal, including any length word.
export type ProofSigningResponse = {request: string; seal: Uint8Array};
export type ProofSigningSelector = (candidate: Uint8Array, firstSeal: Uint8Array) => number;
export type ProofSigningVerifier = (
  signer: {kind: "policy"; member: CpcMember} | {kind: "wallet"; lockHash: string},
  digest: Uint8Array, proof: Uint8Array
) => boolean;

function proofHash(domain: string, value: unknown): string {
  return cpcCommitment(new TextEncoder().encode(domain + "\0" + JSON.stringify(value))).slice(2);
}

function proofRoutes(binding: ProofWalletBinding, plans: ProofSigningSource["routes"], capacity: number) {
  cpcCheck(Array.isArray(plans) && plans.length >= 2 && plans.length <= 32 &&
    Array.isArray(binding.routes) && binding.routes.length === plans.length, "invalid proof alternatives");
  const sessions = new Set<string>();
  const local = (value: readonly number[], maximum: number) => {
    cpcCheck(Array.isArray(value) && value.length <= maximum, "invalid proof local length");
    return Array.from(value, n => {
      cpcCheck(Number.isInteger(n) && n >= 0 && n <= 255, "invalid proof local byte");
      return n;
    });
  };
  const routes = Array.from(plans, (plan: readonly ProofSigningCall[], index) => {
    const pin = binding.routes[index];
    cpcShape(pin, "session", "layout");
    const {session, layout} = pin;
    cpcCheck(typeof session === "string" && /^[0-9a-f]{64}$/.test(session) && !sessions.has(session), "invalid proof session");
    sessions.add(session);
    cpcCheck(Array.isArray(plan) && plan.length >= 2 && plan.length < 32, "invalid proof signer count");
    let size = 0;
    const calls = Array.from(plan, (input: ProofSigningCall) => {
      cpcShape(input, "site", "member", "placeholder", "personalization", "prefix", "suffix");
      const site = lockReviewWord(input.site);
      packedSite(site);
      const member = cpcMember(input.member);
      cpcCheck(member.algorithm <= 255 && member.key.endsWith("0".repeat(24)), "invalid hex4 signer");
      const placeholder = lockReviewWord(input.placeholder);
      size += placeholder;
      cpcCheck(placeholder > 0 && placeholder <= 65536 && size <= capacity, "invalid proof reservation");
      return {site, member, placeholder, personalization: local(input.personalization, 16),
        prefix: local(input.prefix, 256), suffix: local(input.suffix, 256)};
    });
    const canonical = calls.map(({site, member, placeholder, personalization, prefix, suffix}) => [
      site, {algorithm: member.algorithm, key: cpcHashBytes(member.key), verifier: cpcHashBytes(member.verifier),
        encoding: member.encoding}, placeholder, personalization, prefix, suffix
    ]);
    cpcCheck(proofHash("cellscript-proof-wallet-layout-v1", canonical) === layout, "proof route differs from preflight");
    return {session, calls};
  });
  const common = proofHash("cellscript-signing-proof-routes-v1", Array.from(sessions));
  return {common, routes};
}

function proofPayload(seal: Uint8Array, encoding: CpcEncoding) {
  if (encoding.kind === "fixed") {
    cpcCheck(seal.length === encoding.bytes, "incorrect fixed proof length");
    return seal;
  }
  const proof = lockReviewFixed(seal, 1, encoding.maximum);
  cpcCheck(proof.length >= encoding.minimum, "short framed proof");
  return proof;
}

function proofRequest(session: string, writer: number, transcript: {kind: "packed" | "lock"; value: unknown},
    descriptor: string, digest: readonly number[], predecessors: [number, string][]) {
  // Preserve the exact Rust Request order, including the tagged coverage.
  const message = {kind: "blake2b256" as const, digest: Array.from(digest)};
  const request = {session, writer, transcript, descriptor, message, predecessors};
  return {id: proofHash("cellscript-checkpoint-request-v1", request), request};
}

/** Replay an ordered policy from its authenticated native preflight and the
 * wallet's own routes. Verify each raw signature with the supplied signer
 * and digest. Only a complete replay exposes packed bytes for final review. */
export function reviewProofSigning(source: ProofSigningSource, replies: readonly ProofSigningResponse[],
    verify: ProofSigningVerifier, select: ProofSigningSelector) {
  const {tx, cell} = cpcSnapshot(source.packed, source.spent);
  const binding = structuredClone(source.binding);
  cpcShape(binding, "profile", "proposal", "input_output", "input_data", "policy", "wallet", "common_request", "routes");
  cpcCheck(binding.profile === "cellscript-proof-wallet-v1" &&
    binding.proposal === cpcCommitment(tx) && binding.input_output === cpcCommitment(cell.output) &&
    binding.input_data === cpcCommitment(cell.data), "changed proof proposal or input");
  const [raw, slots] = lockReviewTable(tx, 2);
  const [head, extra] = lockReviewTable(slots, 2);
  const [original, input, output] = lockReviewTable(lockReviewFixed(head, 1, tx.length), 3);
  const zero = lockReviewFixed(original, 1, 65);
  cpcCheck(zero.length === 65 && zero.every(b => !b), "expected an empty wallet reservation");
  const [lock, second, third] = lockReviewTable(lockReviewFixed(extra, 1, tx.length), 3);
  const reserved = lockReviewFixed(lock, 1, tx.length);
  cpcCheck(!second.length && !third.length && reserved.every(b => !b), "invalid proof Lock");
  const [, , policy] = lockReviewTable(cell.output, 3);
  const [code, kind] = lockReviewTable(policy, 3);
  cpcCheck(kind[0] === 4 && lockReviewHex(code) === GENERATED_ARTIFACT_HASH &&
    cpcCommitment(policy) === binding.policy && cpcCommitment(lockReviewCell(cell.output)) === binding.wallet,
    "wrong proof deployment");
  const lockHash = Uint8Array.from(cpcHashBytes(binding.wallet));
  // Resolve the input and its OutPoint before calling the first verifier.
  const profile = {kind: "secp-sighash"} as const;
  reviewResolvedLockMessage(tx, [cell], lockHash, profile);
  const {common, routes} = proofRoutes(binding, source.routes, reserved.length);
  cpcCheck(Array.isArray(replies) && replies.length <= 32 && typeof verify === "function" && typeof select === "function",
    "invalid proof responses or authority");
  const responses = Array.from(replies, (r: ProofSigningResponse) => {
    cpcShape(r, "request", "seal");
    const {request, seal} = r;
    cpcCheck(typeof request === "string" && seal instanceof Uint8Array && seal.length > 0 && seal.length <= 65536,
      "invalid encoded response");
    return {request, seal: new Uint8Array(seal)};
  });
  const accepted: [number, string][] = [];
  const parts: ResolvedSigningTranscript["parts"][number][] = [
    {frame: "raw", span: {offset: raw.byteOffset - tx.byteOffset, length: raw.length}}
  ];
  function issue(call: ProofSigningCall, session: string, packed: Uint8Array) {
    const mode = {kind: "blake2b256" as const, personalization: call.personalization};
    const transcript = {mode, parts: parts.slice(), prefix: call.prefix, suffix: call.suffix};
    const result = reviewSigningSite(call.site, packed, transcript);
    cpcCheck(result.message.kind === "blake2b256", "expected a proof digest");
    return proofRequest(session, accepted.length, {kind: "packed", value: transcript},
      result.descriptor, result.message.digest, accepted.slice());
  }
  const commonCall = routes[0].calls[0];
  const first = issue(commonCall, common, tx);
  cpcCheck(first.id === binding.common_request, "different common proof request");
  for (const route of routes.slice(1)) {
    const call = route.calls[0];
    cpcCheck(call.placeholder === commonCall.placeholder &&
      JSON.stringify(call.member.encoding) === JSON.stringify(commonCall.member.encoding) &&
      issue(call, common, tx).id === first.id, "different common proof request");
  }
  if (!responses.length) return {stage: "proof" as const, route: null, candidate: binding.proposal, pending: first};
  const root = responses[0];
  cpcCheck(root.request === first.id, "stale common proof");
  const verified = new Map<string, boolean>();
  const proof = proofPayload(root.seal, commonCall.member.encoding);
  for (const route of routes) {
    const {member} = route.calls[0];
    const identity = JSON.stringify(member);
    if (verified.has(identity)) continue;
    const valid = verify({kind: "policy", member: structuredClone(member)}, Uint8Array.from(first.request.message.digest), proof.slice());
    cpcCheck(typeof valid === "boolean", "expected synchronous proof verification");
    verified.set(identity, valid);
  }
  cpcCheck(Array.from(verified.values()).filter(Boolean).length === 1, "proof must authenticate exactly one member");
  const prefix = [root.seal];
  let used = commonCall.placeholder;
  const build = (walletHead: Uint8Array) => {
    const bytes = cpcWithApprovals(raw, walletHead, cpcJoin([...prefix, reserved.subarray(used)]));
    cpcCheck(bytes.length + cell.output.length + cell.data.length <= cpcByteLimit, "oversized proof candidate");
    return bytes;
  };
  let packed = build(head);
  const decision = () => {
    const index = select(packed.slice(), root.seal.slice());
    cpcCheck(Number.isSafeInteger(index) && index >= 0 && index < routes.length, "unknown proof route");
    cpcCheck(verified.get(JSON.stringify(routes[index].calls[0].member)), "route requires a different proof member");
    return index;
  };
  const route = decision();
  const {session, calls} = routes[route];
  const selected = proofHash("cellscript-signing-selected-route-v1", [common, session]);
  cpcCheck(responses.length <= calls.length + 1, "responses outside the selected route");
  const wallet = responses[calls.length];
  // The dedicated Lock is the last payload. The actual encoded seals,
  // including their length words, determine all subsequent coordinates.
  let offset = tx.length - reserved.length;
  for (const [i, call] of calls.entries()) {
    const pending = issue(call, i === 0 ? common : selected, packed);
    const reply = responses[i];
    if (!reply) return {stage: "policy" as const, route, candidate: cpcCommitment(packed), pending, member: call.member};
    cpcCheck(reply.request === pending.id, "stale proof request at writer " + i);
    if (i > 0) {
      const proof = proofPayload(reply.seal, call.member.encoding);
      cpcCheck(verify({kind: "policy", member: structuredClone(call.member)},
        Uint8Array.from(pending.request.message.digest), proof.slice()) === true, "rejected proof at writer " + i);
      prefix.push(reply.seal);
      used += call.placeholder;
      packed = build(head);
      cpcCheck(decision() === route, "changed proof route");
      cpcCheck(issue(call, selected, packed).id === reply.request, "proof changes its own request");
    }
    accepted.push([i, cpcCommitment(reply.seal)]);
    parts.push({frame: "raw", span: {offset, length: reply.seal.length}});
    offset += reply.seal.length;
  }
  const review = reviewResolvedLockMessage(packed, [cell], lockHash, profile);
  const pending = proofRequest(selected, calls.length, {kind: "lock", value: review.coverage},
    review.descriptor, review.digest, accepted);
  if (!wallet) return {stage: "wallet" as const, route, candidate: cpcCommitment(packed), pending, walletLockHash: binding.wallet};
  cpcCheck(wallet.seal.length === 65, "wrong wallet seal width");
  cpcCheck(wallet.request === pending.id, "stale final wallet request");
  cpcCheck(verify({kind: "wallet", lockHash: binding.wallet}, Uint8Array.from(review.digest), wallet.seal.slice()) === true,
    "rejected final wallet");
  packed = build(cpcBytes(cpcTable(cpcBytes(wallet.seal), input, output)));
  cpcCheck(decision() === route, "wallet changes the proof route");
  const final = reviewResolvedLockMessage(packed, [cell], lockHash, profile);
  cpcCheck(final.descriptor === review.descriptor && final.digest.every((b, i) => b === review.digest[i]),
    "wallet changes its own request");
  return {stage: "assembled" as const, route, candidate: cpcCommitment(packed), pending: null, packed};
}
