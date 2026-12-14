interface FixedWireContract {
  readonly schema_hash: string;
  readonly encoded_bytes: number;
  readonly fields: readonly { readonly name: string; readonly ty: string; readonly width: number }[];
}

type FixedWireCatalog = Readonly<Record<string, FixedWireContract>>;

function fixedWireContracts(entries: readonly (readonly [string, FixedWireContract])[]): FixedWireCatalog {
  for (const [, contract] of entries) {
    for (const field of contract.fields) Object.freeze(field);
    Object.freeze(contract.fields);
    Object.freeze(contract);
  }
  return Object.freeze(Object.fromEntries(entries));
}

function requireFixedContract(contracts: FixedWireCatalog, type: string): FixedWireContract {
  if (typeof type !== "string" || !Object.hasOwn(contracts, type)) {
    throw new Error("Fixed record type is not supported by the selected artifact catalog");
  }
  return contracts[type];
}

function isCanonicalFixedField(field: FixedWireContract["fields"][number], value: Uint8Array): boolean {
  return value.length > 0 && value.length === field.width && (field.ty !== "bool" || (value.length === 1 && value[0] <= 1));
}

/** Encode one fixed Cell from exact named field bytes in declaration order. */
export function encodeFixedCellData(type: string, fields: Readonly<Record<string, Uint8Array>>): Uint8Array {
  return encodeFixedFields(requireFixedContract(fixedCellContracts, type), fields);
}

/** Encode one ordinary struct. Supply nested records as exact field bytes. */
export function encodeFixedStructData(type: string, fields: Readonly<Record<string, Uint8Array>>): Uint8Array {
  return encodeFixedFields(requireFixedContract(fixedStructContracts, type), fields);
}

function encodeFixedFields(contract: FixedWireContract, fields: Readonly<Record<string, Uint8Array>>): Uint8Array {
  if (fields === null || typeof fields !== "object" || Array.isArray(fields)
      || Reflect.ownKeys(fields).length !== contract.fields.length) {
    throw new Error("Fixed record fields must exactly match the source declaration");
  }
  const values: Uint8Array[] = [];
  for (const field of contract.fields) {
    if (!Object.hasOwn(fields, field.name)) throw new Error("Fixed record is missing a declared field");
    const value = fields[field.name];
    if (!(value instanceof Uint8Array) || value.length !== field.width) {
      throw new Error("Fixed record fields require exact-width byte arrays");
    }
    // Snapshot caller-owned bytes before reading later fields or getters.
    const snapshot = new Uint8Array(value);
    if (!isCanonicalFixedField(field, snapshot)) throw new Error("Fixed record field width or boolean value is not canonical");
    values.push(snapshot);
  }
  const data = new Uint8Array(contract.encoded_bytes);
  let cursor = 0;
  for (const value of values) { data.set(value, cursor); cursor += value.length; }
  return data;
}

/** Decode the selected artifact's fixed Cell layout into independent field bytes. */
export function decodeFixedCellData(type: string, data: Uint8Array): Readonly<Record<string, Uint8Array>> {
  return decodeFixedFields(requireFixedContract(fixedCellContracts, type), data);
}

/** Decode exactly one ordinary struct. Nested fields retain their wire bytes. */
export function decodeFixedStructData(type: string, data: Uint8Array): Readonly<Record<string, Uint8Array>> {
  return decodeFixedFields(requireFixedContract(fixedStructContracts, type), data);
}

export type WitnessProjectionResult = WitnessReadFailure | {
  readonly ok: true;
  readonly slot: number;
  readonly view: WitnessBytesViewType;
  readonly payload_offset: number;
  readonly payload_length: number;
  readonly offset: number;
  readonly bytes: Uint8Array;
};

export interface FixedStructProjection {
  readonly offset: number;
  readonly width: number;
  /** Copy just this field from the bounded payload, or return null for a short prefix. */
  read(data: Uint8Array, base: number): Uint8Array | null;
  /** Read one field at a payload-relative base. Both result offsets are witness-relative. */
  readWitness(witnesses: readonly Uint8Array[], slot: number, view: WitnessBytesViewType, base: number): WitnessProjectionResult;
}

/** Resolve an ordinary struct field from the generated catalog once per layout. */
export function fixedStructProjection(type: string, path: readonly string[]): FixedStructProjection {
  let record = requireFixedContract(fixedStructContracts, type);
  if (!Array.isArray(path) || !path.length) throw new Error("Fixed struct projection requires a field path");
  let offset = 0;
  for (let i = 0; i < path.length; i++) {
    const name = path[i];
    const position = record.fields.findIndex(field => field.name === name);
    if (position < 0) throw new Error("Unknown fixed struct field");
    for (let j = 0; j < position; j++) offset += record.fields[j].width;
    const field = record.fields[position];
    const width = field.width;
    if (i + 1 === path.length) {
      const read = (data: Uint8Array, base: number): Uint8Array | null => {
        if (!(data instanceof Uint8Array) || !Number.isSafeInteger(base) || base < 0) {
          throw new Error("Fixed struct projection requires bytes and a nonnegative safe offset");
        }
        if (offset + width > data.length - base) return null;
        const start = base + offset;
        const value = new Uint8Array(data.subarray(start, start + width));
        if (!isCanonicalFixedField(field, value)) throw new Error("Fixed record field width or boolean value is not canonical");
        return value;
      };
      return Object.freeze({
        offset, width, read,
        readWitness(witnesses: readonly Uint8Array[], slot: number, view: WitnessBytesViewType, base: number): WitnessProjectionResult {
          const payload = selectWitnessPayload(witnesses, slot, view);
          if (payload.ok === false) return payload;
          const bytes = read(payload.bytes, base);
          if (bytes === null) return witnessReadFailure("bounds-check-failed");
          return {
            ok: true, slot, view: payload.view, payload_offset: payload.offset, payload_length: payload.bytes.length,
            offset: payload.offset + base + offset, bytes
          };
        }
      });
    }
    record = requireFixedContract(fixedStructContracts, field.ty);
    if (record.encoded_bytes !== width) throw new Error("Nested struct size differs from its field width");
  }
  throw new Error("Fixed struct projection requires a field path");
}

function decodeFixedFields(contract: FixedWireContract, data: Uint8Array): Readonly<Record<string, Uint8Array>> {
  if (!(data instanceof Uint8Array) || data.length === 0 || data.length !== contract.encoded_bytes) {
    throw new Error("Fixed record does not match the declared size");
  }
  const snapshot = new Uint8Array(data);
  const fields = new Map<string, Uint8Array>();
  let cursor = 0;
  for (const field of contract.fields) {
    const value = snapshot.slice(cursor, cursor + field.width);
    if (!isCanonicalFixedField(field, value) || fields.has(field.name)) {
      throw new Error("Fixed record field width, name or boolean value is not canonical");
    }
    fields.set(field.name, value);
    cursor += field.width;
  }
  if (cursor !== snapshot.length) throw new Error("Fixed record contains bytes outside the declared fields");
  return Object.fromEntries(fields);
}
