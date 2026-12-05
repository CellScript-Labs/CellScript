interface FixedCellWireContract {
  readonly schema_hash: string;
  readonly encoded_bytes: number;
  readonly fields: readonly { readonly name: string; readonly ty: string; readonly width: number }[];
}

function requireFixedCellContract(type: string): FixedCellWireContract {
  const contracts: Readonly<Record<string, FixedCellWireContract>> = fixedCellContracts;
  if (!Object.hasOwn(contracts, type)) throw new Error("Fixed Cell type is not supported by this artifact");
  return contracts[type];
}

function isCanonicalFixedCellField(field: FixedCellWireContract["fields"][number], value: Uint8Array): boolean {
  return value.length > 0 && value.length === field.width && (field.ty !== "bool" || (value.length === 1 && value[0] <= 1));
}

/** Encode a supported flat fixed Cell schema from exact named field bytes.
 * Scalars use little-endian bytes; bool is exactly 0 or 1. This neither signs
 * the transaction nor authenticates metadata or experimental artifact proofs. */
export function encodeFixedCellData(type: string, fields: Readonly<Record<string, Uint8Array>>): Uint8Array {
  const contract = requireFixedCellContract(type);
  if (fields === null || typeof fields !== "object" || Array.isArray(fields)
      || Reflect.ownKeys(fields).length !== contract.fields.length) {
    throw new Error("Fixed Cell fields must exactly match the source declaration");
  }
  const values: Uint8Array[] = [];
  for (const field of contract.fields) {
    if (!Object.hasOwn(fields, field.name)) throw new Error("Fixed Cell is missing a declared field");
    const value = fields[field.name];
    if (!(value instanceof Uint8Array) || !isCanonicalFixedCellField(field, value)) {
      throw new Error("Fixed Cell field width or boolean value is not canonical");
    }
    // Snapshot caller-owned bytes before reading later fields or getters.
    values.push(new Uint8Array(value));
  }
  const data = new Uint8Array(contract.encoded_bytes);
  let cursor = 0;
  for (const value of values) { data.set(value, cursor); cursor += value.length; }
  return data;
}

/** Decode the selected artifact's fixed Cell layout into independent field bytes. */
export function decodeFixedCellData(type: string, data: Uint8Array): Readonly<Record<string, Uint8Array>> {
  const contract = requireFixedCellContract(type);
  if (!(data instanceof Uint8Array) || data.length === 0 || data.length !== contract.encoded_bytes) {
    throw new Error("Fixed Cell data does not match the declared size");
  }
  const snapshot = new Uint8Array(data);
  const fields = new Map<string, Uint8Array>();
  let cursor = 0;
  for (const field of contract.fields) {
    const value = snapshot.slice(cursor, cursor + field.width);
    if (!isCanonicalFixedCellField(field, value) || fields.has(field.name)) {
      throw new Error("Fixed Cell field width, name or boolean value is not canonical");
    }
    fields.set(field.name, value);
    cursor += field.width;
  }
  if (cursor !== snapshot.length) throw new Error("Fixed Cell data contains bytes outside the declared fields");
  return Object.fromEntries(fields);
}
