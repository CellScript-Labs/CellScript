
// SPDX-License-Identifier: MIT
// Read-only reconstruction of the standalone checker's closed Lock profiles.
// The caller authenticates the deployment, live observations and profile.
export type ResolvedLockCell = {out_point: Uint8Array; output: Uint8Array; data: Uint8Array};
type LockRange = {slot: number; offset: number; length: number};
type LockColumn = "inputs" | "outputs" | "cell_deps" | "header_deps";
type LockSegment = Record<LockColumn, {start: number; count: number}>;
export type ResolvedLockField =
  | {kind: "raw-without-cell-deps"}
  | {kind: "output" | "output-data"; index: number}
  | {kind: "lock-args"; offset: number; length: number}
  | {kind: "witness-range"; range: LockRange};
export type ResolvedLockProfile =
  | {kind: "resolved-fields"; personalization: readonly number[]; fields: readonly ResolvedLockField[]}
  | {kind: "secp-sighash"}
  | {kind: "resolved-inputs"; personalization: readonly number[]; message?: LockRange}
  | {kind: "resolved-group"; personalization: readonly number[]}
  | {kind: "resolved-segment"; personalization: readonly number[]; message: LockRange; segment: LockSegment};
type LockUpdateSource =
  | {kind: "raw-without-cell-deps"}
  | {kind: "lock-args"; index: number; offset: number; length: number}
  | {kind: "witness-range"; range: LockRange}
  | {kind: "transaction-hash"}
  | {kind: "count"; column: "inputs" | "outputs" | "cell-deps" | "header-deps"}
  | {kind: "input" | "output" | "output-data" | "resolved-cell" | "input-data" | "cell-dep" | "header-dep"; index: number}
  | {kind: "group-head"; slot: number; zero_offset: number; zero_bytes: number}
  | {kind: "input-type" | "output-type" | "group-witness" | "extra"; slot: number};
type LockUpdate = {source: LockUpdateSource; frame: "none" | "u32-le" | "u64-le"; bytes: number; payload_hash: string};

function lockReviewCheck(ok: unknown, reason: string): asserts ok {
  if (!ok) throw new Error("Resolved Lock message: " + reason);
}

function lockReviewWord(n: number): number {
  lockReviewCheck(Number.isInteger(n) && n >= 0 && n <= 0xffffffff, "expected u32");
  return n;
}

// Construct every value in checker serialization order. Incoming object
// property order must have no bearing on the descriptor.
function lockReviewProfile(profile: ResolvedLockProfile): ResolvedLockProfile {
  function shape(value: unknown, ...keys: string[]) {
    lockReviewCheck(value && typeof value === "object" && !Array.isArray(value)
      && Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key)), "invalid profile fields");
  }
  function range(value: LockRange): LockRange {
    shape(value, "slot", "offset", "length");
    const {slot, offset, length} = value;
    return {slot: lockReviewWord(slot), offset: lockReviewWord(offset), length: lockReviewWord(length)};
  }
  const {kind} = profile;
  if (kind === "secp-sighash") {
    shape(profile, "kind");
    return {kind};
  }
  lockReviewCheck(Array.isArray(profile.personalization) && profile.personalization.length === 16, "expected 16 domain bytes");
  const personalization = Array.from(profile.personalization, n => {
    lockReviewCheck(Number.isInteger(n) && n >= 0 && n < 256, "invalid domain byte");
    return n;
  });
  if (kind === "resolved-fields") {
    shape(profile, "kind", "personalization", "fields");
    const {fields} = profile;
    lockReviewCheck(Array.isArray(fields) && fields.length > 0 && fields.length <= 32, "invalid ordered field count");
    const normalized: ResolvedLockField[] = [];
    for (let i = 0; i < fields.length; i++) {
      const field = fields[i];
      const kind = field.kind;
      if (kind === "raw-without-cell-deps") {
        shape(field, "kind");
        normalized.push({kind});
      } else if (kind === "output" || kind === "output-data") {
        shape(field, "kind", "index");
        normalized.push({kind, index: lockReviewWord(field.index)});
      } else if (kind === "lock-args") {
        shape(field, "kind", "offset", "length");
        normalized.push({kind, offset: lockReviewWord(field.offset), length: lockReviewWord(field.length)});
      } else {
        lockReviewCheck(kind === "witness-range", "unsupported field");
        shape(field, "kind", "range");
        normalized.push({kind, range: range(field.range)});
      }
    }
    return {kind, personalization, fields: normalized};
  }
  if (kind === "resolved-group") {
    shape(profile, "kind", "personalization");
    return {kind, personalization};
  }
  if (kind === "resolved-inputs") {
    if (profile.message === undefined) {
      shape(profile, "kind", "personalization");
      return {kind, personalization};
    }
    shape(profile, "kind", "personalization", "message");
    return {kind, personalization, message: range(profile.message)};
  }
  lockReviewCheck(kind === "resolved-segment", "unsupported profile");
  shape(profile, "kind", "personalization", "message", "segment");
  const {segment} = profile;
  shape(segment, "inputs", "outputs", "cell_deps", "header_deps");
  const column = (key: LockColumn) => {
    const selection = segment[key];
    shape(selection, "start", "count");
    return {start: lockReviewWord(selection.start), count: lockReviewWord(selection.count)};
  };
  return {kind, personalization, message: range(profile.message), segment: {
    inputs: column("inputs"), outputs: column("outputs"), cell_deps: column("cell_deps"), header_deps: column("header_deps")
  }};
}

function lockReviewU32(data: Uint8Array, offset = 0): number {
  lockReviewCheck(offset + 4 <= data.length, "truncated length");
  return new DataView(data.buffer, data.byteOffset + offset, 4).getUint32(0, true);
}

function lockReviewTable(data: Uint8Array, fields?: number): Uint8Array[] {
  lockReviewCheck(lockReviewU32(data) === data.length, "wrong table length");
  if (fields === undefined && data.length === 4) return [];
  const head = lockReviewU32(data, 4);
  const count = head / 4 - 1;
  lockReviewCheck(Number.isInteger(count) && count > 0 && count <= 256 && head <= data.length &&
    (fields === undefined || count === fields), "invalid table header");
  const result: Uint8Array[] = [];
  let start = head;
  for (let i = 1; i <= count; i++) {
    const end = i === count ? data.length : lockReviewU32(data, 4 + i * 4);
    lockReviewCheck(end >= start && end <= data.length, "invalid field offset");
    result.push(data.subarray(start, end));
    start = end;
  }
  return result;
}

function lockReviewFixed(data: Uint8Array, width: number, limit: number): Uint8Array {
  const count = lockReviewU32(data);
  lockReviewCheck(count <= limit && 4 + count * width === data.length, "invalid vector extent");
  return data.subarray(4);
}

function lockReviewCell(output: Uint8Array): Uint8Array {
  const [capacity, lock, type] = lockReviewTable(output, 3);
  lockReviewCheck(capacity.length === 8, "invalid capacity");
  for (const script of type.length ? [lock, type] : [lock]) {
    lockReviewCheck(script.length <= 4096, "oversized Script");
    const [hash, kind, args] = lockReviewTable(script, 3);
    lockReviewCheck(hash.length === 32 && kind.length === 1 && [0,1,2,4].includes(kind[0]), "invalid Script");
    lockReviewFixed(args, 1, 4096);
  }
  return lock;
}

function lockReviewHex(data: Uint8Array): string {
  return Array.from(data, n => n.toString(16).padStart(2, "0")).join("");
}

function lockReviewRows(data: Uint8Array, width: number, limit: number): Uint8Array[] {
  const bytes = lockReviewFixed(data, width, limit);
  const keys = new Set<string>();
  const rows: Uint8Array[] = [];
  for (let index = 0; index < bytes.length; index += width) {
    const row = bytes.subarray(index, index + width);
    if (width === 37) lockReviewCheck(row[36] <= 1, "invalid dependency type");
    const key = lockReviewHex(width === 44 ? row.subarray(8) : row.subarray(0, 36));
    lockReviewCheck(!keys.has(key), "duplicate dependency or spent OutPoint");
    keys.add(key);
    rows.push(row);
  }
  return rows;
}

/** Rebuild the ordered updates, normalized payload hashes and message.
 * This grants no authority to sign, edit bytes or trust an observed Cell. */
export function reviewResolvedLockMessage(packed: Uint8Array, supplied: readonly ResolvedLockCell[],
                                          lockHash: Uint8Array, requested: ResolvedLockProfile) {
  const schema = "cellscript-resolved-lock-message-v1";
  const limit = 16 * 1024 * 1024;
  const profile = lockReviewProfile(requested);
  lockReviewCheck(packed instanceof Uint8Array && packed.length <= limit && Array.isArray(supplied)
    && supplied.length <= 256 && lockHash instanceof Uint8Array && lockHash.length === 32, "invalid transaction, inputs or Lock");
  let remaining = limit - packed.length;
  for (const cell of supplied) {
    lockReviewCheck(cell.out_point instanceof Uint8Array && cell.out_point.length === 36 &&
      cell.output instanceof Uint8Array && cell.data instanceof Uint8Array, "invalid observed Cell");
    remaining -= cell.output.length + cell.data.length;
    lockReviewCheck(remaining >= 0, "resolved inputs exceed byte budget");
  }
  const utf8 = new TextEncoder();
  const ckb = utf8.encode("ckb-default-hash");
  const hash = (data: Uint8Array) => lockReviewHex(transcriptBlake2b(ckb, [data]));
  const [raw, slots] = lockReviewTable(packed, 2);
  const [version, deps, headers, spends, created, data] = lockReviewTable(raw, 6);
  lockReviewCheck(version.length === 4 && lockReviewU32(version) === 0, "unsupported transaction version");
  const cellDeps = lockReviewRows(deps, 37, 64);
  const headerDeps = lockReviewRows(headers, 32, 64);
  const rows = lockReviewRows(spends, 44, 256);
  const outputs = lockReviewTable(created);
  for (const output of outputs) lockReviewCell(output);
  const outputData = lockReviewTable(data).map(value => lockReviewFixed(value, 1, 4 * 1024 * 1024));
  lockReviewCheck(outputs.length === outputData.length && supplied.length === rows.length, "incorrect Cell count");
  const lock_hash = lockReviewHex(lockHash);
  const group_inputs: number[] = [];
  const inputs = rows.map((row, index) => {
    const {out_point, output, data} = supplied[index];
    const point = lockReviewHex(row.subarray(8));
    lockReviewCheck(point === lockReviewHex(out_point), "input OutPoint mismatch");
    if (hash(lockReviewCell(output)) === lock_hash) group_inputs.push(index);
    return {out_point: point, output_hash: hash(output), data_hash: hash(data)};
  });
  const witnesses = lockReviewTable(slots).map(value => lockReviewFixed(value, 1, limit));
  const head = group_inputs[0];
  lockReviewCheck(head !== undefined && head < witnesses.length, "missing Lock group or head witness");
  const omitted = new Set(witnesses.keys());
  const updates: LockUpdate[] = [];
  const chunks: Uint8Array[] = [];
  const lengthWord = (n: number, width = 4) => {
    const bytes = new Uint8Array(width);
    new DataView(bytes.buffer).setUint32(0, lockReviewWord(n), true);
    return bytes;
  };
  const append = (source: LockUpdateSource, payload: Uint8Array, frame: LockUpdate["frame"] = "none") => {
    if (frame !== "none") chunks.push(lengthWord(payload.length, frame === "u64-le" ? 8 : 4));
    chunks.push(payload);
    updates.push({source, frame, bytes: payload.length, payload_hash: hash(payload)});
  };
  const resolved = (index: number) => {
    append({kind: "resolved-cell", index}, supplied[index].output);
    append({kind: "input-data", index}, supplied[index].data, "u32-le");
  };
  if ((profile.kind === "resolved-inputs" || profile.kind === "resolved-segment") && profile.message) {
    const range = profile.message;
    const {slot, offset, length} = range;
    lockReviewCheck(slot < witnesses.length && offset + length <= witnesses[slot].length, "witness range outside slot");
    append({kind: "witness-range", range}, witnesses[slot].subarray(offset, offset + length));
    if (length) omitted.delete(slot);
  }
  if (profile.kind === "resolved-fields") {
    const args = lockReviewFixed(lockReviewTable(lockReviewCell(supplied[head].output), 3)[2], 1, 4096);
    let budget = limit;
    const charge = (size: number) => {
      budget -= size;
      lockReviewCheck(budget >= 0, "ordered field bytes exceed signing budget");
    };
    for (const field of profile.fields) {
      switch (field.kind) {
        case "raw-without-cell-deps": {
          // The offsets in this prefix are relative to the inner table.
          // The suffix begins immediately after the original CellDepVec.
          const removed = deps.length - 4;
          const size = raw.length - removed;
          charge(size);
          const prefix = Uint8Array.from(raw.subarray(0, 36));
          const view = new DataView(prefix.buffer);
          for (const i of [0, 12, 16, 20, 24]) view.setUint32(i, lockReviewU32(raw, i) - removed, true);
          view.setUint32(32, 0, true);
          const parts = [prefix, raw.subarray(36 + removed)];
          chunks.push(...parts);
          updates.push({source: field, frame: "none", bytes: size, payload_hash: lockReviewHex(transcriptBlake2b(ckb, parts))});
          break;
        }
        case "output":
        case "output-data": {
          const {index, kind} = field;
          lockReviewCheck(index < outputs.length, "missing output");
          const framed = kind === "output-data";
          const bytes = framed ? outputData[index] : outputs[index];
          charge(bytes.length + (framed ? 4 : 0));
          append(field, bytes, framed ? "u32-le" : "none");
          break;
        }
        case "lock-args": {
          const {kind, offset, length} = field;
          lockReviewCheck(offset + length <= args.length, "range outside Lock args");
          charge(length);
          append({kind, index: head, offset, length}, args.subarray(offset, offset + length));
          break;
        }
        case "witness-range": {
          const {slot, offset, length} = field.range;
          lockReviewCheck(slot < witnesses.length && offset + length <= witnesses[slot].length, "witness range outside slot");
          charge(length);
          append(field, witnesses[slot].subarray(offset, offset + length));
          if (length) omitted.delete(slot);
          break;
        }
      }
    }
  } else if (profile.kind === "resolved-segment") {
    const {segment} = profile;
    const {start, count} = segment.inputs;
    lockReviewCheck(group_inputs.every(i => start <= i && i < start + count), "incomplete Lock group in segment");
    const visit = (key: LockColumn, size: number, emit: (i: number) => void) => {
      const {start, count} = segment[key];
      lockReviewCheck(start + count <= size, "segment exceeds transaction");
      const column = key === "cell_deps" ? "cell-deps" : key === "header_deps" ? "header-deps" : key;
      append({kind: "count", column}, lengthWord(count));
      for (let i = start; i < start + count; i++) emit(i);
    };
    visit("inputs", rows.length, index => {
      append({kind: "input", index}, rows[index]);
      resolved(index);
    });
    visit("outputs", outputs.length, index => {
      append({kind: "output", index}, outputs[index]);
      append({kind: "output-data", index}, outputData[index], "u32-le");
    });
    visit("cell_deps", cellDeps.length, index => append({kind: "cell-dep", index}, cellDeps[index]));
    visit("header_deps", headerDeps.length, index => append({kind: "header-dep", index}, headerDeps[index]));
  } else {
    append({kind: "transaction-hash"}, transcriptBlake2b(ckb, [raw]));
    const frame = profile.kind === "secp-sighash" ? "u64-le" : "u32-le";
    if (profile.kind !== "secp-sighash") for (let i = 0; i < inputs.length; i++) resolved(i);
    if (profile.kind !== "resolved-inputs") {
      const first = witnesses[head];
      const [lock, input, output] = lockReviewTable(first, 3);
      for (const field of [lock, input, output]) if (field.length) lockReviewFixed(field, 1, limit);
      if (profile.kind === "secp-sighash") {
        const seal = lockReviewFixed(lock, 1, 65);
        lockReviewCheck(seal.length === 65, "expected 65-byte seal");
        const zero_offset = seal.byteOffset - first.byteOffset;
        const normalized = Uint8Array.from(first);
        normalized.fill(0, zero_offset, zero_offset + 65);
        append({kind:"group-head", slot:head, zero_offset, zero_bytes:65}, normalized, frame);
      } else {
        append({kind:"input-type", slot:head}, input, frame);
        append({kind:"output-type", slot:head}, output, frame);
      }
      for (const slot of group_inputs) {
        omitted.delete(slot);
        if (slot !== head && slot < witnesses.length) append({kind:"group-witness", slot}, witnesses[slot], frame);
      }
    }
    for (let slot = inputs.length; slot < witnesses.length; slot++) {
      append({kind:"extra", slot}, witnesses[slot], frame);
      omitted.delete(slot);
    }
  }
  const coverage = {profile, lock_hash, group_inputs, inputs, witness_count: witnesses.length,
    omitted_slots: Array.from(omitted), absent_group_slots: group_inputs.filter(i => i >= witnesses.length), updates};
  const descriptor = lockReviewHex(transcriptBlake2b(ckb, [
    utf8.encode(schema), Uint8Array.of(0), utf8.encode(JSON.stringify(coverage))
  ]));
  const domain = profile.kind === "secp-sighash" ? ckb : Uint8Array.from(profile.personalization);
  return {schema, descriptor, packed_hash: hash(packed), coverage, digest: Array.from(transcriptBlake2b(domain, chunks))};
}

// Review a signed prefix on its own and after an append. The caller still
// authenticates the external layout, signers, deployment and permitted edits.
export function reviewResolvedSegmentExtension(
  prior: Uint8Array, priorCells: readonly ResolvedLockCell[],
  extended: Uint8Array, extendedCells: readonly ResolvedLockCell[],
  lockHash: Uint8Array, requested: ResolvedLockProfile
) {
  const profile = lockReviewProfile(requested);
  lockReviewCheck(profile.kind === "resolved-segment", "only a resolved segment permits this extension");
  const old = reviewResolvedLockMessage(prior, priorCells, lockHash, profile);
  const next = reviewResolvedLockMessage(extended, extendedCells, lockHash, profile);
  const equal = (a: Uint8Array, b: Uint8Array) => a.length === b.length && a.every((v,i) => v === b[i]);
  const before = old.coverage;
  const after = next.coverage;
  lockReviewCheck(before.inputs.length < after.inputs.length &&
    JSON.stringify(before.inputs) === JSON.stringify(after.inputs.slice(0, before.inputs.length)) &&
    JSON.stringify(before.group_inputs) === JSON.stringify(after.group_inputs) &&
    JSON.stringify(before.updates) === JSON.stringify(after.updates) &&
    old.digest.every((v,i) => v === next.digest[i]), "changed observations, Lock group or segment message");

  const [oldRaw, oldSlots] = lockReviewTable(prior, 2);
  const [newRaw, newSlots] = lockReviewTable(extended, 2);
  const left = lockReviewTable(oldRaw, 6);
  const right = lockReviewTable(newRaw, 6);
  for (let i = 0; i < 3; i++) {
    lockReviewCheck(equal(left[i], right[i]), "changed transaction version or dependencies");
  }
  const prefix = (a: Uint8Array[], b: Uint8Array[]) => lockReviewCheck(
    a.length < b.length && a.every((v,i) => equal(v,b[i])), "expected an exact transaction prefix");
  prefix(lockReviewRows(left[3], 44, 256), lockReviewRows(right[3], 44, 256));
  prefix(lockReviewTable(left[4]), lockReviewTable(right[4]));
  prefix(lockReviewTable(left[5]), lockReviewTable(right[5]));
  prefix(lockReviewTable(oldSlots), lockReviewTable(newSlots));
  return {prior: old, extended: next};
}
