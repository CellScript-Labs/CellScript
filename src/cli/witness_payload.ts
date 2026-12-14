export type WitnessBytesOwner = "raw" | "lock" | "entry" | "output_type";
export interface WitnessBytesViewType {
  readonly owner: WitnessBytesOwner;
  readonly maximum: number;
}

type WitnessReadFailure = { readonly ok: false; readonly error: CellScriptRuntimeErrorInfo };

export type BoundedWitnessResult =
  | WitnessReadFailure
  | { readonly ok: true; readonly slot: number; readonly view: WitnessBytesViewType; readonly offset: number; readonly bytes: Uint8Array };

function witnessReadFailure(name: string): WitnessReadFailure {
  const error = runtimeErrorInfoByName(name);
  if (!error) throw new Error("Missing bounded witness error in runtime catalog");
  return { ok: false, error };
}

/** Select a physical slot after resolving group coordinates. Copy only the selected payload.
 * A present empty field succeeds. Other BytesOpt payloads are left uninterpreted.
 */
export function boundedWitness(
  witnesses: readonly Uint8Array[], slot: number, view: WitnessBytesViewType,
): BoundedWitnessResult {
  const payload = selectWitnessPayload(witnesses, slot, view);
  if (payload.ok === false) return payload;
  return { ...payload, bytes: payload.bytes.slice() };
}

// Borrow for the duration of a single synchronous read. Public results
// always own a copy of the requested bytes, even for a Node Buffer.
function selectWitnessPayload(
  witnesses: readonly Uint8Array[], slot: number, view: WitnessBytesViewType,
): BoundedWitnessResult {
  if (!Array.isArray(witnesses) || !Number.isSafeInteger(slot) || slot < 0) {
    throw new Error("Expected witnesses and a nonnegative safe slot");
  }
  const { owner, maximum } = view;
  if (owner !== "raw" && owner !== "lock" && owner !== "entry" && owner !== "output_type") {
    throw new Error("Unknown witness payload owner");
  }
  if (!Number.isSafeInteger(maximum) || maximum < 0) throw new Error("Expected a nonnegative safe witness maximum");
  if (maximum > witnessViewMaximum) return witnessReadFailure("witness-bound-exceeded");
  if (!Object.hasOwn(witnesses, slot)) return witnessReadFailure("syscall-failed");
  const data = witnesses[slot];
  if (!(data instanceof Uint8Array)) throw new Error("Expected witness bytes");
  let offset = 0;
  let end = data.byteLength;
  if (owner !== "raw") {
    const table = new DataView(data.buffer, data.byteOffset, end);
    if (end < 16 || table.getUint32(0, true) !== end || table.getUint32(4, true) !== 16) {
      return witnessReadFailure("witness-malformed");
    }
    const entry = table.getUint32(8, true);
    const output = table.getUint32(12, true);
    if (entry < 16 || output < entry) return witnessReadFailure("witness-malformed");
    if (output > end) return witnessReadFailure("witness-field-truncated");
    offset = owner === "lock" ? 16 : owner === "entry" ? entry : output;
    end = owner === "lock" ? entry : owner === "entry" ? output : end;
    if (offset === end) return witnessReadFailure("witness-field-absent");
    if (end - offset < 4 || table.getUint32(offset, true) !== end - offset - 4) {
      return witnessReadFailure("witness-malformed");
    }
    offset += 4;
  }
  if (end - offset > maximum) return witnessReadFailure("witness-bound-exceeded");
  const bytes = new Uint8Array(data.buffer, data.byteOffset + offset, end - offset);
  return { ok: true, slot, view: { owner, maximum }, offset, bytes };
}

