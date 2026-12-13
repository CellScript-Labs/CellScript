// SPDX-License-Identifier: MIT
import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { reviewResolvedLockMessage as review, reviewResolvedSegmentExtension as extend } from './src/index.ts'

const { cases, owner, inputs, extension } = JSON.parse(readFileSync('vectors.json'))
const lock = Uint8Array.from(owner)
const cells = inputs.map(({ out_point, output, data }) => ({
  out_point: Uint8Array.from(out_point), output: Uint8Array.from(output), data: Uint8Array.from(data)
}))
for (const { packed, profile, expected } of cases) {
  const tx = Buffer.from(packed)
  const reversed = Object.fromEntries(Object.entries(profile).reverse())
  const result = review(tx, cells, lock, reversed)
  assert.deepEqual(result, expected)
  assert.deepEqual([...tx], packed)
}
const tx = Uint8Array.from(cases[0].packed)
const one = cases.at(-1).profile
const bad = changes => assert.throws(() => review(tx, cells, lock, {...one,...changes}))
bad({kind:'unknown'})
bad({personalization:one.personalization.slice(1)})
bad({personalization:[...one.personalization.slice(1),256]})
bad({message:{slot:3,offset:130,length:1}})
bad({message:{slot:3,offset:1.5,length:1}})
bad({message:{slot:5,offset:0,length:0}})
bad({segment:{...one.segment,outputs:{start:1,count:2}}})
bad({segment:{...one.segment,inputs:{start:0,count:2}}})
bad({segment:{...one.segment,inputs:{start:1,count:0xffffffff}}})
bad({segment:{...one.segment,header_deps:{start:0,count:-1}}})
bad({unexpected:true})
assert.throws(() => review(tx, cells, new Uint8Array(32), one))
assert.throws(() => review(tx, cells.slice(1), lock, one))
assert.throws(() => review(tx, cells.toReversed(), lock, one))
assert.throws(() => review(tx.subarray(1), cells, lock, one))
const changed = structuredClone(cells)
changed[0].data[0] ^= 1
assert.notEqual(review(tx, changed, lock, one).descriptor, cases.at(-1).expected.descriptor)
assert.notDeepEqual(review(tx, changed, lock, one).digest, cases.at(-1).expected.digest)
changed[0].output[0] ^= 1
assert.throws(() => review(tx, changed, lock, one))

const [raw, absent, ranges] = cases.filter(c => c.profile.kind === 'resolved-fields')
assert.deepEqual(raw.expected.digest, absent.expected.digest)
assert.notEqual(raw.expected.packed_hash, absent.expected.packed_hash)
assert.deepEqual(raw.expected.coverage.omitted_slots, [0, 1, 2, 3, 4])
const fields = f => review(tx, cells, lock, {...ranges.profile, fields:f})
for (const f of [
  [], Array(33).fill({kind:'raw-without-cell-deps'}),
  [{kind:'output-data',index:2}], [{kind:'output',index:0.1}],
  [{kind:'lock-args',offset:20,length:1}], [{kind:'lock-args',offset:1,length:0xffffffff}],
  [{kind:'witness-range',range:{slot:5,offset:0,length:0}}],
  [{kind:'raw-without-cell-deps',offset:0}], [{kind:'raw'}]
]) assert.throws(() => fields(f))
assert.notDeepEqual(fields(ranges.profile.fields.toReversed()).digest, ranges.expected.digest)
assert.notDeepEqual(fields(ranges.profile.fields.slice(0,-1)).digest, ranges.expected.digest)
const replaced = Uint8Array.from(tx)
replaced[12 + 36] ^= 1
const modified = review(replaced, cells, lock, raw.profile)
assert.deepEqual(modified.digest, raw.expected.digest)
assert.equal(modified.descriptor, raw.expected.descriptor)
assert.notEqual(modified.packed_hash, raw.expected.packed_hash)

// The digest omits the first output and the first witness. An append has
// stricter rules and must preserve even those omitted fields.
const more = [...cells, Object.fromEntries(Object.entries(extension.appended).map(([k,v]) => [k,Uint8Array.from(v)]))]
const longer = Buffer.from(extension.packed)
const checked = extend(tx,cells,longer,more,lock,one)
assert.deepEqual(checked,extension.expected)
assert.notEqual(checked.prior.descriptor,checked.extended.descriptor)
assert.deepEqual(checked.prior.digest,checked.extended.digest)
for (const changed of [extension.omittedOutput, extension.omittedSeal].map(x => Buffer.from(x))) {
  assert.deepEqual(review(changed,more,lock,one).digest,checked.prior.digest)
  assert.throws(() => extend(tx,cells,changed,more,lock,one))
}
assert.throws(() => extend(tx,cells,tx,cells,lock,one))
assert.throws(() => extend(tx,cells,longer,more,lock,{kind:'secp-sighash'}))
assert.throws(() => extend(tx,cells,longer,more.slice(1),lock,one))
