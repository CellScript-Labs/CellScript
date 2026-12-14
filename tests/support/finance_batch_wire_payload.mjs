// The four generated packages must agree with the native and VM results.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const cases = JSON.parse(readFileSync('cases.json'))
for (const owner of ['raw', 'lock', 'entry', 'output_type']) {
  const sdk = await import('./' + owner + '/src/index.ts')
  const project = sdk.fixedStructProjection('MultiBatchOperationWire', ['operation', 'amount'])
  const view = { owner, maximum: 104 }
  const rows = cases.filter(record => record.owner === owner)
  assert.equal(rows.length, owner === 'raw' ? 8 : 13)
  for (const { witness, outcome, exit } of rows) {
    // Use a nonzero buffer offset and leave unrelated trailing bytes in
    // the same allocation. A read must respect this exact witness slice.
    const backing = Buffer.alloc(witness.length + 121, 0xf0)
    backing.set(witness, 9)
    const bytes = backing.subarray(9, 9 + witness.length)
    const selected = sdk.boundedWitness([Buffer.alloc(104), bytes], 1, view)
    backing.fill(0xff)
    if ('error' in outcome) {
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
    const expected = amount === null ? sdk.runtimeErrorInfoByName('bounds-check-failed').code
      : Buffer.from(amount).readBigUInt64LE() !== 23n ? 112 : selected.bytes.length < 104 ? 111 : 0
    assert.equal(expected, exit)
  }
  assert.equal(sdk.boundedWitness([], 0, view).error.name, 'syscall-failed')
  assert.equal(sdk.boundedWitness([], 0, { owner, maximum: 65537 }).error.name, 'witness-bound-exceeded')
  const empty = sdk.boundedWitness([Buffer.from(rows[0].witness)], 0, { owner, maximum: 0 })
  assert.equal(empty.ok, true)
  assert.equal(empty.bytes.length, 0)
  assert.throws(() => sdk.boundedWitness([], -1, view))
  assert.throws(() => sdk.boundedWitness([], 0, { owner: 'input_type', maximum: 104 }))
}
