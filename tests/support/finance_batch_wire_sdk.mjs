// The finance SDK produces both records without using generated metadata.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import * as derived from './derived/src/index.ts'
import * as literal from './literal/src/index.ts'

const rows = readFileSync('rows.bin')
const base = 'BatchOperationWire'
const multi = 'MultiBatchOperationWire'
const ordered = rows.subarray(0, 96)
const extended = rows.subarray(96)
assert.equal(rows.length, 200)
assert.deepEqual(derived.fixedStructContracts, literal.fixedStructContracts)

const expected = [
  ['kind', 8], ['owner', 8], ['selector', 8], ['recipient', 8],
  ['amount', 8], ['bound', 8], ['price_limit', 16], ['closing_tick', 8],
  ['steps', 8], ['gross', 8], ['payout', 8]
]

function projectSwap (sdk, schema, tape, start) {
  const size = schema === multi ? 104 : 96
  const check = (path, offset, width) => {
    const field = sdk.fixedStructProjection(schema, path)
    assert.deepEqual([field.offset, field.width], [offset, width])
    const value = tape.subarray(start + offset, start + offset + width)
    for (let available = 0; available <= size; available++) {
      const selected = field.read(tape.subarray(0, start + available), start)
      if (available < offset + width) assert.equal(selected, null)
      else assert.deepEqual(Buffer.from(selected), value)
    }
    const source = Buffer.from(tape)
    const selected = field.read(source, start)
    const view = { owner: 'raw', maximum: source.length }
    const found = field.readWitness([Buffer.alloc(0), Buffer.alloc(0), source], 2, view, start)
    source.fill(0xff)
    assert.deepEqual(Buffer.from(selected), value)
    assert.deepEqual(found, {
      ok: true, slot: 2, view, payload_offset: 0, payload_length: tape.length, offset: start + offset, bytes: selected
    })
    assert.equal(found.bytes.buffer.byteLength, width)
    assert.equal(field.read(tape, Number.MAX_SAFE_INTEGER), null)
    return selected
  }
  let offset = 0
  const fields = {}
  for (const [name, width] of expected) {
    fields[name] = check(schema === multi ? ['operation', name] : [name], offset, width)
    offset += width
  }
  const operation = sdk.encodeFixedStructData(base, fields)
  if (schema === multi) {
    assert.deepEqual(check(['operation'], 0, 96), operation)
    const pool = check(['pool'], 96, 8)
    assert.deepEqual(Buffer.from(sdk.encodeFixedStructData(multi, { operation, pool })), tape.subarray(start, start + size))
  } else {
    assert.throws(() => sdk.fixedStructProjection(schema, ['pool']))
    assert.deepEqual(Buffer.from(operation), tape.subarray(start, start + size))
  }
}

function roundTrip (sdk) {
  assert.equal(sdk.builderManifest.failure_abi, null)
  assert.deepEqual(sdk.protocolFailureCatalog, [])
  assert.equal(sdk.failureCandidatesForExit(1).protocol, null)
  assert.equal(sdk.failureCandidatesForExit(1).runtime.name, 'syscall-failed')
  projectSwap(sdk, base, readFileSync('ordered.bin'), 168)
  projectSwap(sdk, multi, readFileSync('multi.bin'), 288)
  const { fixedStructContracts: schemas, decodeFixedStructData: decode, encodeFixedStructData: encode } = sdk
  assert.equal(schemas[base].encoded_bytes, 96)
  assert.equal(schemas[multi].encoded_bytes, 104)
  assert.equal(schemas.BothRows.encoded_bytes, 200)
  const source = Buffer.from(extended)
  const { operation, pool } = decode(multi, source)
  source.fill(0xff)
  assert.deepEqual(Buffer.from(operation), ordered)
  assert.equal(Buffer.from(pool).readBigUInt64LE(), 1n)
  const fields = decode(base, operation)
  assert.deepEqual(Object.keys(fields), expected.map(([name]) => name))
  let start = 0
  for (const [name, length] of expected) {
    assert.deepEqual(Buffer.from(fields[name]), ordered.subarray(start, start + length))
    start += length
  }
  assert.equal(start, 96)
  assert.throws(() => decode(base, extended))
  assert.throws(() => decode(multi, ordered))
  assert.throws(() => encode(multi, { operation: extended, pool }))
  assert.throws(() => encode(base, { ...fields, amount: new Uint8Array(16) }))
  assert.throws(() => sdk.decodeFixedCellData(base, ordered))
  assert.throws(() => sdk.encodeFixedCellData(multi, { operation, pool }))
  const first = encode(base, Object.fromEntries(Object.entries(fields).reverse()))
  const second = encode(multi, { pool, operation: first })
  return encode('BothRows', { data: Buffer.concat([first, second]) })
}

const encoded = roundTrip(derived)
assert.deepEqual(encoded, roundTrip(literal))
assert.deepEqual(Buffer.from(encoded), rows)
process.stdout.write(encoded)
