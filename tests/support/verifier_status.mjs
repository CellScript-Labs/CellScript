import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'

const program = readFileSync('child.bin')
const cases = JSON.parse(readFileSync('cases.json'))
const seen = new Set()
for (const { dir, name, inputs, event, expected } of cases) {
  const sdk = await import('./' + dir + '/src/index.ts')
  const args = inputs.map(part => Uint8Array.from(part))
  const review = (parts, status) => sdk.reviewStatusVerifier(name, program, parts, status)
  assert.deepEqual(sdk.statusVerifierBindings, [expected.binding])
  assert.deepEqual(review(args, event), expected)
  assert.throws(() => { sdk.statusVerifierBindings[0].code_hash = '0'.repeat(64) })
  if (seen.has(dir)) continue
  seen.add(dir)
  const wrong = Buffer.from(program)
  wrong[0] ^= 1
  assert.throws(() => sdk.reviewStatusVerifier(name, wrong, args, event))
  assert.throws(() => sdk.reviewStatusVerifier('other', program, args, event))
  for (const bad of [
    { kind: 'wait-failed', child_exit: 0 }, { kind: 'spawn-failed', child_exit: 17 },
    { kind: 'waited', child_exit: 128 }, { kind: 'waited', child_exit: -129 },
    { kind: 'waited', child_exit: 0.5 }, { kind: 'waited' }, { kind: 'replaced', child_exit: 0 }
  ]) assert.throws(() => review(args, bad))
  const empty = new Uint8Array()
  if (expected.binding.adapter === 'hex4-v1') {
    assert.throws(() => review([], event))
    assert.throws(() => review([new Uint8Array(256), empty, empty, Uint8Array.of(0)], event))
    assert.equal(review([new Uint8Array(256), empty, empty, empty], event).argv[0].length, 512)
  } else {
    assert.throws(() => review([empty], event))
    assert.throws(() => review([Uint8Array.of(1, 2)], event))
  }
  if (expected.binding.operation === 'exec') {
    assert.throws(() => review(args, { kind: 'waited', child_exit: 0 }))
  } else {
    assert.throws(() => review(args, { kind: 'replaced' }))
    assert.throws(() => review(args, { kind: 'exec-failed' }))
  }
}
assert.deepEqual(seen, new Set(['exec', 'hex', 'replace', 'status']))

