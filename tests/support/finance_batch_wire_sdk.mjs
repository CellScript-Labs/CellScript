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

function roundTrip (sdk) {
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
  const expected = [
    ['kind', 8], ['owner', 8], ['selector', 8], ['recipient', 8],
    ['amount', 8], ['bound', 8], ['price_limit', 16], ['closing_tick', 8],
    ['steps', 8], ['gross', 8], ['payout', 8]
  ]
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
