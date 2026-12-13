
// SPDX-License-Identifier: MIT
// Included only for artifacts with typed transaction hash operations.
export interface PackedTranscript {
  personalization: Uint8Array;
  prefix: Uint8Array;
  spans: readonly {offset: number; length: number}[];
  suffix: Uint8Array;
}

type ByteConstraint = {kind: "dynamic"} | {kind: "literal"; bytes: readonly number[]} | {kind: "width"; length: number};
type Coordinate = {kind: "dynamic" | "out-of-range"} | {kind: "literal"; value: number}
  | {kind: "packed-u32-le"; offset: number; subtract: number; add: number};
type ColumnConstraint = {kind: "dynamic"} | {kind: "ordered"; values: readonly Coordinate[]};

type SigningOperationId = {profile: string; entry: string; block: number; operation: number; digest: number};
type PackedSigningOperation = SigningOperationId & {
  kind: "packed"; frames: readonly string[];
  offsets: number; lengths: number; prefix: number; suffix: number;
  personalization: {kind: "local"; id: number} | {kind: "ckb-default-hash"};
  constraints: {offsets: ColumnConstraint; lengths: ColumnConstraint;
                prefix: ByteConstraint; suffix: ByteConstraint; personalization: ByteConstraint};
};
type SigningOperation = PackedSigningOperation | (SigningOperationId & {kind: "raw-without-cell-deps"});

function transcriptOperation(index: number): SigningOperation {
  if (!Number.isSafeInteger(index) || index < 0 || index >= signingTranscripts.length) {
    throw new Error("Unknown signing site");
  }
  return signingTranscripts[index];
}

function packedSite(index: number): PackedSigningOperation {
  const site = transcriptOperation(index);
  if (site.kind !== "packed") throw new Error("Expected a packed gather operation");
  return site;
}

/** The typed operation fixes both the raw projection and its hash parameters.
 * Authenticate the selected entry and Lock independently. */
export function reviewRawTransactionSite(index: number, packed: Uint8Array, supplied: readonly ResolvedLockCell[],
                                         lockHash: Uint8Array) {
  const site = transcriptOperation(index);
  if (site.kind !== "raw-without-cell-deps" || site.profile !== "cellscript-raw-without-cell-deps-blake2b-256-v1") {
    throw new Error("Expected a raw transaction operation with empty CellDeps");
  }
  return reviewResolvedLockMessage(packed, supplied, lockHash, {
    kind: "resolved-fields",
    personalization: Array.from(new TextEncoder().encode("ckb-default-hash")),
    fields: [{kind: "raw-without-cell-deps"}]
  });
}

function checkTranscriptArguments(index: number, packed: Uint8Array, input: PackedTranscript): void {
  const rules = packedSite(index).constraints;
  const bytes = (rule: ByteConstraint, actual: Uint8Array) =>
    rule.kind === "dynamic" || (rule.kind === "width" && actual.length === rule.length) ||
    (rule.kind === "literal" && actual.length === rule.bytes.length && rule.bytes.every((b, i) => actual[i] === b));
  const view = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  const column = (rule: ColumnConstraint, key: "offset" | "length") =>
    rule.kind === "dynamic" || (rule.kind === "ordered" && rule.values.length === input.spans.length &&
      rule.values.every((item, i) => {
        const n = input.spans[i][key];
        if (item.kind === "dynamic") return true;
        if (item.kind === "literal") return n === item.value;
        if (item.kind !== "packed-u32-le" || item.offset > view.byteLength - 4) return false;
        const start = view.getUint32(item.offset, true) - item.subtract;
        return start >= 0 && start + item.add === n;
      }));
  if (!bytes(rules.personalization, input.personalization) || !bytes(rules.prefix, input.prefix) ||
      !bytes(rules.suffix, input.suffix) || !column(rules.offsets, "offset") || !column(rules.lengths, "length")) {
    throw new Error("Resolved transcript arguments differ from the typed hash operation");
  }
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
  const site = packedSite(index);
  const frames: readonly string[] = site.frames;
  if (frames.length !== 0) {
    throw new Error("Framed signing operations require reviewSigningSite");
  }
  const kind: string = site.personalization.kind;
  if (kind === "ckb-default-hash") {
    const domain = new TextEncoder().encode("ckb-default-hash");
    if (input.personalization.length !== domain.length || domain.some((b, i) => input.personalization[i] !== b)) {
      throw new Error("Incorrect fixed transcript domain");
    }
  } else if (kind !== "local") {
    throw new Error("Unknown transcript domain binding");
  }
  checkTranscriptArguments(index, packed, input);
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

export interface PackedTranscriptReview {
  readonly site: PackedSigningOperation;
  readonly descriptorHash: string;
  readonly digest: string;
  readonly packedLength: number;
  readonly personalization: string;
  readonly prefix: string;
  readonly suffix: string;
  readonly reads: readonly { offset: number; length: number }[];
  readonly excluded: readonly { offset: number; length: number }[];
  readonly summary: string;
}

/**
 * Review resolved arguments to one packed read operation. The descriptor
 * hashes the exact Rust wire shape, including ordering and domain length.
 * Exclusions describe direct reads only. Locals can depend on other data.
 */
export function reviewPackedTranscript(index: number, packed: Uint8Array, input: PackedTranscript): PackedTranscriptReview {
  const site = packedSite(index);
  if (!Number.isSafeInteger(index) || !site || String(site.profile) !== "cellscript-packed-transaction-blake2b-256-v1" ||
      !(packed instanceof Uint8Array) || packed.length > 0xffffffff || !Array.isArray(input.spans) || input.spans.length > 32) {
    throw new Error("Unknown transcript site or invalid packed input");
  }
  const copy = (bytes: Uint8Array, limit: number) => {
    if (!(bytes instanceof Uint8Array) || bytes.length > limit) throw new Error("Invalid local transcript bytes");
    return new Uint8Array(bytes);
  };
  const personalization = copy(input.personalization, 16);
  const prefix = copy(input.prefix, 256);
  const suffix = copy(input.suffix, 256);
  const spans = input.spans.map(({offset, length}) => ({offset, length}));
  const digest = packedTranscriptDigest(index, packed, {personalization, prefix, spans, suffix});
  const utf8 = new TextEncoder();
  const descriptor = JSON.stringify({
    personalization: Array.from(personalization), prefix: Array.from(prefix), spans, suffix: Array.from(suffix)
  });
  const hash = transcriptBlake2b(utf8.encode("ckb-default-hash"), [
    utf8.encode(site.profile), Uint8Array.of(0), utf8.encode(descriptor)
  ]);
  const hex = (bytes: Uint8Array) => Array.from(bytes, b => b.toString(16).padStart(2, "0")).join("");
  const excluded: {offset: number; length: number}[] = [];
  let cursor = 0;
  for (const {offset, length} of spans.slice().sort((a, b) => a.offset - b.offset)) {
    if (length === 0) continue;
    if (offset > cursor) excluded.push({offset: cursor, length: offset - cursor});
    cursor = Math.max(cursor, offset + length);
  }
  if (cursor < packed.length) excluded.push({offset: cursor, length: packed.length - cursor});
  const ranges = (items: typeof spans) =>
    items.map(({offset, length}) => "[" + offset + ", " + (offset + length) + ")").join(", ") || "none";
  const summary = "BLAKE2b-256 with personalization 0x" + hex(personalization) + ". " +
    "Hash " + prefix.length + " prefix bytes, packed ranges " + ranges(spans) +
    " in order, then " + suffix.length + " suffix bytes. Outside direct reads in the " + packed.length +
    "-byte transaction are " + ranges(excluded) + ".";
  return {site: {...site}, descriptorHash: hex(hash), digest: hex(digest), packedLength: packed.length,
          personalization: hex(personalization), prefix: hex(prefix), suffix: hex(suffix), reads: spans, excluded, summary};
}

/** Match the profile, framing and arguments against an admitted builder
 * site before constructing the descriptor or hashing any signing bytes. */
export function reviewSigningSite(index: number, packed: Uint8Array, input: ResolvedSigningTranscript) {
  if (!Number.isSafeInteger(index) || index < 0 || index >= signingTranscripts.length) {
    throw new Error("Unknown signing site");
  }
  return resolveSigningMessage(packed, input, ({mode, parts, prefix, suffix}, plain) => {
    const site = packedSite(index);
    const frames: readonly string[] = site.frames;
    const profile = plain ? "cellscript-packed-transaction-blake2b-256-v1" : "cellscript-framed-transaction-blake2b-256-v1";
    if (mode.kind !== "blake2b256" || site.profile !== profile ||
        (plain ? frames.length !== 0 : frames.length !== parts.length || frames.some((f, i) => f !== parts[i].frame))) {
      throw new Error("Signing frames differ from the typed hash operation");
    }
    const personalization = mode.personalization;
    if (String(site.personalization.kind) === "ckb-default-hash" &&
        (!plain || String.fromCharCode(...personalization) !== "ckb-default-hash")) {
      throw new Error("Incorrect fixed transcript domain");
    }
    checkTranscriptArguments(index, packed, {
      personalization: Uint8Array.from(personalization), prefix: Uint8Array.from(prefix),
      suffix: Uint8Array.from(suffix), spans: parts.map(p => p.span)
    });
  });
}
