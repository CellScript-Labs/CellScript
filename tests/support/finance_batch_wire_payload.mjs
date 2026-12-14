// The four generated packages must agree with the native and VM results.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const cases = JSON.parse(readFileSync('cases.json'))
const wrapped = JSON.parse(readFileSync('wrapped.json'))
for (const owner of ['raw', 'lock', 'entry', 'output_type']) {
  const sdk = await import('./' + owner + '/src/index.ts')
  const project = sdk.fixedStructProjection('MultiBatchOperationWire', ['operation', 'amount'])
  const view = { owner, maximum: 104 }
  const rows = cases.filter(record => record.owner === owner)
  const swaps = wrapped.filter(record => record.owner === owner)
  assert.equal(swaps.length, 6)
  for (const { schema, path, start, base, maximum, length, witness, amount } of swaps) {
    const bytes = Buffer.from(witness)
    const field = sdk.fixedStructProjection(schema, path)
    const view = { owner, maximum }
    const found = field.readWitness([new Uint8Array(), new Uint8Array(), bytes], 2, view, base)
    bytes.fill(0xff)
    assert.equal(base, schema === 'BatchOperationWire' ? 168 : 288)
    if (length < base + 40) {
      assert.equal(found.error.name, 'bounds-check-failed')
    } else {
      assert.deepEqual(found, {
        ok: true, slot: 2, view, payload_offset: start, payload_length: length,
        offset: start + base + 32, bytes: Uint8Array.from(amount)
      })
    }
  }
  assert.equal(rows.length, owner === 'raw' ? 8 : 13)
  for (const { witness, outcome, exit } of rows) {
    // Use a nonzero buffer offset and leave unrelated trailing bytes in
    // the same allocation. A read must respect this exact witness slice.
    const backing = Buffer.alloc(witness.length + 121, 0xf0)
    backing.set(witness, 9)
    const bytes = backing.subarray(9, 9 + witness.length)
    const inputs = [Buffer.alloc(104), bytes]
    const selected = sdk.boundedWitness(inputs, 1, view)
    const projected = project.readWitness(inputs, 1, view, 0)
    const beyond = project.readWitness(inputs, 1, view, Number.MAX_SAFE_INTEGER)
    backing.fill(0xff)
    if ('error' in outcome) {
      assert.deepEqual(projected, selected)
      assert.deepEqual(beyond, selected)
      assert.equal(selected.ok, false)
      assert.equal(selected.error.name, outcome.error)
      assert.equal(selected.error.code, exit)
      continue
    }
    assert.equal(selected.ok, true)
    assert.equal(selected.slot, 1)
    assert.equal(selected.offset, outcome.offset)
    assert.deepEqual(selected.view, view)
    assert.deepEqual([...selected.bytes], outcome.payload)
    const amount = project.read(selected.bytes, 0)
    assert.deepEqual(amount === null ? null : [...amount], outcome.amount)
    assert.equal(beyond.error.name, 'bounds-check-failed')
    if (amount === null) assert.deepEqual(projected, beyond)
    else {
      assert.deepEqual(projected, {
        ok: true, slot: 1, view, payload_offset: outcome.offset, payload_length: selected.bytes.length,
        offset: outcome.offset + 32, bytes: amount
      })
      assert.equal(projected.bytes.buffer.byteLength, 8)
    }
    const expected = amount === null ? sdk.runtimeErrorInfoByName('bounds-check-failed').code
      : Buffer.from(amount).readBigUInt64LE() !== 23n ? 112 : selected.bytes.length < 104 ? 111 : 0
    assert.equal(expected, exit)
  }
  assert.equal(sdk.boundedWitness([], 0, view).error.name, 'syscall-failed')
  assert.equal(project.readWitness([], 0, view, Number.MAX_SAFE_INTEGER).error.name, 'syscall-failed')
  assert.equal(project.readWitness([], 0, { owner, maximum: 65537 }, 0).error.name, 'witness-bound-exceeded')
  assert.equal(sdk.boundedWitness([], 0, { owner, maximum: 65537 }).error.name, 'witness-bound-exceeded')
  const empty = sdk.boundedWitness([Buffer.from(rows[0].witness)], 0, { owner, maximum: 0 })
  assert.equal(empty.ok, true)
  assert.equal(empty.bytes.length, 0)
  assert.throws(() => sdk.boundedWitness([], -1, view))
  assert.throws(() => sdk.boundedWitness([], 0, { owner: 'input_type', maximum: 104 }))
}
